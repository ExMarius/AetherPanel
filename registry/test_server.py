import http.client
import json
import threading
import unittest

from server import RegistryHTTPServer


class RegistryHTTPTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.server = RegistryHTTPServer(("127.0.0.1", 0))
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()
        cls.port = cls.server.server_address[1]

    @classmethod
    def tearDownClass(cls) -> None:
        cls.server.shutdown()
        cls.server.server_close()
        cls.thread.join(timeout=5)

    def request(self, method: str, path: str, body=None):
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        payload = None if body is None else json.dumps(body)
        headers = {"Content-Type": "application/json"} if payload is not None else {}
        connection.request(method, path, body=payload, headers=headers)
        response = connection.getresponse()
        data = json.loads(response.read().decode("utf-8"))
        connection.close()
        return response.status, data

    def test_register_list_and_delete(self) -> None:
        entry = {"name": "Survival", "address": "tcABCDEFGHIJKLMNOP", "port": 25565}
        status, published = self.request("PUT", "/servers/abc123", entry)
        self.assertEqual(status, 200)
        self.assertEqual(published["id"], "abc123")

        status, servers = self.request("GET", "/servers")
        self.assertEqual(status, 200)
        self.assertIn(published, servers)

        status, _ = self.request("DELETE", "/servers/abc123")
        self.assertEqual(status, 200)
        status, servers = self.request("GET", "/servers")
        self.assertEqual(status, 200)
        self.assertNotIn(published, servers)

    def test_rejects_invalid_address_and_port(self) -> None:
        status, _ = self.request(
            "PUT", "/servers/abc123", {"name": "Bad", "address": "not-tailcat", "port": 25565}
        )
        self.assertEqual(status, 400)
        status, _ = self.request(
            "PUT", "/servers/abc123", {"name": "Bad", "address": "tcABCDEFGHIJKLMNOP", "port": 0}
        )
        self.assertEqual(status, 400)

    def test_health(self) -> None:
        status, body = self.request("GET", "/health")
        self.assertEqual(status, 200)
        self.assertEqual(body, {"ok": True})


if __name__ == "__main__":
    unittest.main()
