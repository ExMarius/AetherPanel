//! Answers WebRTC offers that arrive through a Nostr relay, as the Fabric client sends them.
//!
//! Usage: webrtc-interop-peer <relay-url> <pubkey-file>
//!
//! Writes its public key to <pubkey-file>, then for every offer: creates the
//! answer, trickles ICE candidates, and echoes every data-channel message back.

mod nip44;
mod nostr;

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMessage};
use webrtc::api::APIBuilder;
use webrtc::data_channel::RTCDataChannel;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::ice_transport::ice_candidate::{RTCIceCandidate, RTCIceCandidateInit};
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

struct Signal {
    kind: String,
    value: Value,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let relay_url = args.get(1).context("usage: webrtc-interop-peer <relay-url> <pubkey-file>")?.clone();
    let pubkey_file = args.get(2).context("missing pubkey file")?.clone();

    let identity = Arc::new(nostr::Identity::generate()?);
    std::fs::write(&pubkey_file, identity.pubkey())?;
    println!("[rust-peer] public key {}", identity.pubkey());

    let (ws, _) = connect_async(&relay_url).await.context("cannot connect to relay")?;
    let (mut sink, mut stream) = ws.split();
    let my_kind = nostr::kind_for_topic(&nostr::self_topic(identity.pubkey()));
    let req = json!(["REQ", "inbox", { "kinds": [my_kind], "#p": [identity.pubkey()] }]);
    sink.send(WsMessage::Text(req.to_string().into())).await?;
    println!("[rust-peer] subscribed to kind {my_kind}");

    let api = Arc::new(APIBuilder::new().build());
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    let mut sessions: HashMap<String, mpsc::UnboundedSender<Signal>> = HashMap::new();

    loop {
        tokio::select! {
            frame = stream.next() => {
                let frame = match frame {
                    Some(Ok(frame)) => frame,
                    Some(Err(error)) => return Err(error.into()),
                    None => bail!("relay closed the connection"),
                };
                let WsMessage::Text(text) = frame else { continue };
                let Ok(parsed) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                if parsed.get(0).and_then(Value::as_str) != Some("EVENT") {
                    continue;
                }
                let Some(event) = parsed.get(2) else { continue };
                let from = event["pubkey"].as_str().unwrap_or_default().to_string();
                let content = event["content"].as_str().unwrap_or_default();
                let plaintext = match nip44::conversation_key(&identity.secret(), &from)
                    .and_then(|key| nip44::decrypt(&key, content))
                {
                    Ok(plaintext) => plaintext,
                    Err(error) => {
                        println!("[rust-peer] ignored event from {from}: {error:#}");
                        continue;
                    }
                };
                let message: Value = match serde_json::from_str(&plaintext) {
                    Ok(message) => message,
                    Err(_) => continue,
                };
                let session = message["session"].as_str().unwrap_or_default().to_string();
                let kind = message["type"].as_str().unwrap_or_default().to_string();
                let signal = Signal { kind: kind.clone(), value: message.clone() };

                if kind == "offer" {
                    println!("[rust-peer] offer for session {session} from {from}");
                    let (tx, rx) = mpsc::unbounded_channel();
                    sessions.insert(session.clone(), tx.clone());
                    let _ = tx.send(signal);
                    tokio::spawn(run_session(
                        api.clone(),
                        identity.clone(),
                        out_tx.clone(),
                        from,
                        session,
                        rx,
                    ));
                } else if let Some(tx) = sessions.get(&session) {
                    if tx.send(signal).is_err() {
                        sessions.remove(&session);
                    }
                }
            }
            outgoing = out_rx.recv() => {
                if let Some(text) = outgoing {
                    sink.send(WsMessage::Text(text.into())).await?;
                }
            }
        }
    }
}

fn publish(out: &mpsc::UnboundedSender<String>, identity: &nostr::Identity, peer: &str, message: &Value) -> Result<()> {
    let topic = nostr::self_topic(peer);
    let kind = nostr::kind_for_topic(&topic);
    let key = nip44::conversation_key(&identity.secret(), peer)?;
    let content = nip44::encrypt(&message.to_string(), &key)?;
    let tags = json!([["x", topic], ["p", peer]]);
    let event = nostr::sign_event(identity, kind, &tags, &content)?;
    out.send(json!(["EVENT", event]).to_string()).map_err(|_| anyhow!("relay writer stopped"))?;
    Ok(())
}

async fn run_session(
    api: Arc<webrtc::api::API>,
    identity: Arc<nostr::Identity>,
    out: mpsc::UnboundedSender<String>,
    peer: String,
    session: String,
    mut signals: mpsc::UnboundedReceiver<Signal>,
) {
    if let Err(error) = session_loop(&api, &identity, &out, &peer, &session, &mut signals).await {
        println!("[rust-peer] session {session} ended with error: {error:#}");
    } else {
        println!("[rust-peer] session {session} closed");
    }
}

async fn session_loop(
    api: &webrtc::api::API,
    identity: &nostr::Identity,
    out: &mpsc::UnboundedSender<String>,
    peer: &str,
    session: &str,
    signals: &mut mpsc::UnboundedReceiver<Signal>,
) -> Result<()> {
    let pc = Arc::new(api.new_peer_connection(RTCConfiguration::default()).await?);

    let (ice_tx, mut ice_rx) = mpsc::unbounded_channel::<RTCIceCandidateInit>();
    pc.on_ice_candidate(Box::new(move |candidate: Option<RTCIceCandidate>| {
        let tx = ice_tx.clone();
        Box::pin(async move {
            if let Some(candidate) = candidate {
                if let Ok(init) = candidate.to_json() {
                    let _ = tx.send(init);
                }
            }
        })
    }));

    let (state_tx, mut state_rx) = mpsc::unbounded_channel::<RTCPeerConnectionState>();
    pc.on_peer_connection_state_change(Box::new(move |state: RTCPeerConnectionState| {
        let tx = state_tx.clone();
        Box::pin(async move {
            let _ = tx.send(state);
        })
    }));

    pc.on_data_channel(Box::new(move |channel: Arc<RTCDataChannel>| {
        Box::pin(async move {
            println!("[rust-peer] data channel '{}' opened by offerer", channel.label());
            let echo = channel.clone();
            channel.on_message(Box::new(move |message: DataChannelMessage| {
                let echo = echo.clone();
                Box::pin(async move {
                    if let Err(error) = echo.send(&message.data).await {
                        println!("[rust-peer] echo failed: {error}");
                    }
                })
            }));
        })
    }));

    let offer = signals.recv().await.ok_or_else(|| anyhow!("no offer"))?;
    let offer_sdp = offer.value["sdp"].as_str().ok_or_else(|| anyhow!("offer without sdp"))?.to_string();
    pc.set_remote_description(RTCSessionDescription::offer(offer_sdp)?).await?;
    let answer = pc.create_answer(None).await?;
    pc.set_local_description(answer.clone()).await?;
    publish(
        out,
        identity,
        peer,
        &json!({ "v": 1, "type": "answer", "from": identity.pubkey(), "to": peer,
                 "session": session, "sdpType": "answer", "sdp": answer.sdp }),
    )?;
    println!("[rust-peer] answer sent for session {session}");

    loop {
        tokio::select! {
            Some(init) = ice_rx.recv() => {
                publish(out, identity, peer, &json!({
                    "v": 1, "type": "candidate", "from": identity.pubkey(), "to": peer,
                    "session": session, "candidate": init.candidate,
                    "sdpMid": init.sdp_mid, "sdpMLineIndex": init.sdp_mline_index,
                }))?;
            }
            signal = signals.recv() => {
                let Some(signal) = signal else { break };
                if signal.kind == "candidate" {
                    if let Some(candidate) = signal.value["candidate"].as_str() {
                        let init = RTCIceCandidateInit {
                            candidate: candidate.to_string(),
                            sdp_mid: signal.value["sdpMid"].as_str().map(str::to_string),
                            sdp_mline_index: signal.value["sdpMLineIndex"].as_u64().map(|i| i as u16),
                            username_fragment: None,
                        };
                        pc.add_ice_candidate(init).await?;
                    }
                } else if signal.kind == "candidates" {
                    if let Some(entries) = signal.value["candidates"].as_array() {
                        for entry in entries {
                            if let Some(candidate) = entry["candidate"].as_str() {
                                let init = RTCIceCandidateInit {
                                    candidate: candidate.to_string(),
                                    sdp_mid: entry["sdpMid"].as_str().map(str::to_string),
                                    sdp_mline_index: entry["sdpMLineIndex"].as_u64().map(|i| i as u16),
                                    username_fragment: None,
                                };
                                pc.add_ice_candidate(init).await?;
                            }
                        }
                    }
                }
            }
            Some(state) = state_rx.recv() => {
                println!("[rust-peer] session {session} state {state}");
                if matches!(
                    state,
                    RTCPeerConnectionState::Closed | RTCPeerConnectionState::Failed | RTCPeerConnectionState::Disconnected
                ) {
                    break;
                }
            }
        }
    }
    pc.close().await?;
    Ok(())
}
