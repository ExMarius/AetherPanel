//! Server-list status of a Minecraft server on this machine: players, MOTD,
//! version and the status round-trip time. Uses the public status protocol
//! on 127.0.0.1, so it works for any Java edition server without plugins.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

const QUERY_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PACKET: i32 = 1 << 20;
const MOTD_MAX_CHARS: usize = 120;

#[derive(Debug, Clone)]
pub struct Status {
    pub players: u32,
    pub max: u32,
    pub motd: String,
    pub version: String,
    pub latency_ms: u64,
}

pub async fn query(port: u16) -> Result<Status> {
    timeout(QUERY_TIMEOUT, query_inner(port))
        .await
        .context("the server did not answer the status request")?
}

async fn query_inner(port: u16) -> Result<Status> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .context("cannot connect to the local server")?;
    stream.set_nodelay(true)?;

    let mut handshake = Vec::new();
    write_varint(&mut handshake, 0x00);
    write_varint(&mut handshake, 0); // protocol version: any value works for status
    write_string(&mut handshake, "127.0.0.1");
    handshake.extend_from_slice(&port.to_be_bytes());
    write_varint(&mut handshake, 1); // next state: status
    send_packet(&mut stream, &handshake).await?;
    send_packet(&mut stream, &[0x00]).await?;

    let (id, body) = read_packet(&mut stream).await?;
    if id != 0x00 {
        bail!("unexpected status packet {id}");
    }
    let mut pos = 0;
    let json_text = string_from(&body, &mut pos)?;

    // Ping packet: the server echoes the payload, so the round-trip is the latency.
    let mut ping = vec![0x01];
    ping.extend_from_slice(&0i64.to_be_bytes());
    let started = Instant::now();
    send_packet(&mut stream, &ping).await?;
    let _ = read_packet(&mut stream).await?;
    let latency_ms = started.elapsed().as_millis() as u64;

    parse_status(&json_text, latency_ms)
}

fn parse_status(text: &str, latency_ms: u64) -> Result<Status> {
    let value: Value = serde_json::from_str(text).context("invalid status JSON")?;
    let players = value["players"]["online"].as_u64().unwrap_or(0) as u32;
    let max = value["players"]["max"].as_u64().unwrap_or(0) as u32;
    let version = value["version"]["name"].as_str().unwrap_or("").chars().take(40).collect();
    let motd: String = plain_text(&value["description"])
        .chars()
        .take(MOTD_MAX_CHARS)
        .collect();
    Ok(Status {
        players,
        max,
        motd: motd.trim().to_string(),
        version,
        latency_ms,
    })
}

/// Flattens a chat component (`"text"`, or an object with `text` and `extra`) and drops colour codes.
fn plain_text(component: &Value) -> String {
    let mut out = String::new();
    match component {
        Value::String(text) => out.push_str(text),
        Value::Object(map) => {
            if let Some(Value::String(text)) = map.get("text") {
                out.push_str(text);
            }
            if let Some(Value::Array(extra)) = map.get("extra") {
                for part in extra {
                    out.push_str(&plain_text(part));
                }
            }
        }
        _ => {}
    }
    let mut clean = String::new();
    let mut skip_next = false;
    for ch in out.chars() {
        if skip_next {
            skip_next = false;
        } else if ch == '\u{a7}' {
            skip_next = true;
        } else if !ch.is_control() {
            clean.push(ch);
        }
    }
    clean
}

fn write_varint(buf: &mut Vec<u8>, mut value: u32) {
    loop {
        if value & !0x7f == 0 {
            buf.push(value as u8);
            return;
        }
        buf.push(((value & 0x7f) | 0x80) as u8);
        value >>= 7;
    }
}

fn write_string(buf: &mut Vec<u8>, text: &str) {
    write_varint(buf, text.len() as u32);
    buf.extend_from_slice(text.as_bytes());
}

async fn send_packet(stream: &mut TcpStream, body: &[u8]) -> Result<()> {
    let mut frame = Vec::with_capacity(body.len() + 5);
    write_varint(&mut frame, body.len() as u32);
    frame.extend_from_slice(body);
    stream.write_all(&frame).await?;
    Ok(())
}

async fn read_varint(stream: &mut TcpStream) -> Result<i32> {
    let mut value: i32 = 0;
    for shift in 0..5 {
        let byte = stream.read_u8().await?;
        value |= i32::from(byte & 0x7f) << (7 * shift);
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    bail!("VarInt is too long")
}

async fn read_packet(stream: &mut TcpStream) -> Result<(i32, Vec<u8>)> {
    let len = read_varint(stream).await?;
    if !(1..=MAX_PACKET).contains(&len) {
        bail!("invalid packet length {len}");
    }
    let mut buf = vec![0u8; len as usize];
    stream.read_exact(&mut buf).await?;
    let mut pos = 0;
    let id = varint_from(&buf, &mut pos)?;
    Ok((id, buf[pos..].to_vec()))
}

fn varint_from(buf: &[u8], pos: &mut usize) -> Result<i32> {
    let mut value: i32 = 0;
    for shift in 0..5 {
        let byte = *buf.get(*pos).context("truncated VarInt")?;
        *pos += 1;
        value |= i32::from(byte & 0x7f) << (7 * shift);
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    bail!("VarInt is too long")
}

fn string_from(buf: &[u8], pos: &mut usize) -> Result<String> {
    let len = varint_from(buf, pos)?;
    if len < 0 {
        bail!("negative string length");
    }
    let end = pos.checked_add(len as usize).context("string too long")?;
    let bytes = buf.get(*pos..end).context("truncated string")?;
    *pos = end;
    String::from_utf8(bytes.to_vec()).context("string is not UTF-8")
}

#[cfg(test)]
mod tests {
    use super::{parse_status, plain_text, varint_from, write_varint};
    use serde_json::json;

    #[test]
    fn varint_round_trip() {
        for value in [0u32, 1, 127, 128, 25_565, 1 << 20] {
            let mut buf = Vec::new();
            write_varint(&mut buf, value);
            let mut pos = 0;
            assert_eq!(varint_from(&buf, &mut pos).unwrap(), value as i32);
            assert_eq!(pos, buf.len());
        }
    }

    #[test]
    fn reads_players_motd_and_version() {
        let text = json!({
            "version": {"name": "Paper 1.21.1", "protocol": 767},
            "players": {"max": 20, "online": 3},
            "description": {"text": "", "extra": [{"text": "\u{a7}aHello "}, {"text": "world"}]}
        })
        .to_string();
        let status = parse_status(&text, 12).unwrap();
        assert_eq!((status.players, status.max, status.latency_ms), (3, 20, 12));
        assert_eq!(status.motd, "Hello world");
        assert_eq!(status.version, "Paper 1.21.1");
    }

    #[test]
    fn plain_text_accepts_plain_strings() {
        assert_eq!(plain_text(&json!("A \u{a7}cB")), "A B");
    }
}
