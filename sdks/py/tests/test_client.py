from __future__ import annotations

import os
import shutil
import subprocess
import tempfile
import threading
import time
import unittest
from pathlib import Path

from membridge_client import (
    MembridgeApiError,
    MembridgeClient,
    MembridgeTransportError,
)


def find_binary() -> Path:
    repo = Path(__file__).resolve().parents[3]
    target = Path(os.environ.get("CARGO_TARGET_DIR", repo / "target"))
    suffix = ".exe" if os.name == "nt" else ""
    candidates = [
        os.environ.get("MEMBRIDGED_BIN"),
        target / "release" / f"membridged{suffix}",
        target / "debug" / f"membridged{suffix}",
    ]
    for candidate in candidates:
        if candidate and Path(candidate).exists():
            return Path(candidate)
    raise unittest.SkipTest("build membridged before running Python SDK tests")


class ClientIntegrationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.binary = find_binary()
        cls.data_dir = Path(tempfile.mkdtemp(prefix="membridge-py-"))
        cls.process = subprocess.Popen(
            [
                str(cls.binary),
                "serve",
                "--data-dir",
                str(cls.data_dir),
                "--port",
                "0",
                "--no-worker",
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        guard = threading.Timer(20.0, cls.process.kill)
        guard.start()
        base_url = None
        try:
            assert cls.process.stdout is not None
            for _ in range(200):
                line = cls.process.stdout.readline()
                if not line:
                    break
                marker = "listening: "
                if marker in line:
                    base_url = line.split(marker, 1)[1].strip()
                    break
        finally:
            guard.cancel()
        if not base_url:
            cls.process.kill()
            raise RuntimeError("daemon did not report a listening URL")

        token = (cls.data_dir / "session.token").read_text(encoding="utf-8").strip()
        cls.client = MembridgeClient(base_url, token)

    @classmethod
    def tearDownClass(cls) -> None:
        if cls.process.poll() is None:
            cls.process.kill()
            cls.process.wait(timeout=10)
        for _ in range(20):
            try:
                shutil.rmtree(cls.data_dir)
                break
            except OSError:
                time.sleep(0.1)

    def test_remember_and_find(self) -> None:
        remembered = self.client.remember(
            namespace="py-test",
            type="finding",
            title="Python client integration",
            tags=["security"],
            data={"source": "python", "ok": True},
        )
        self.assertTrue(remembered["id"].startswith("mb_"))
        self.assertEqual(remembered["visibility"], "local")

        page = self.client.find(
            namespace="py-test",
            type="finding",
            tags=["security"],
            text="Python client",
        )
        self.assertEqual(page["total"], 1)
        self.assertEqual(page["rulesStatus"], "stale")
        self.assertEqual(page["items"][0]["id"], remembered["id"])
        self.assertEqual(page["items"][0]["source"], "local")
        self.assertEqual(page["items"][0]["data"]["source"], "python")

    def test_share_is_durable_and_idempotent_without_a_node(self) -> None:
        memory = self.client.remember(
            namespace="py-share",
            type="note",
            title="Share from Python",
            data={},
        )
        first = self.client.share(
            memory["id"], "axiom-team", expected_access_policy="private"
        )
        self.assertEqual(first["status"], "blocked")
        self.assertEqual(first["state"]["code"], "node_unavailable")
        self.assertFalse(first["deduplicated"])

        second = self.client.share(
            memory["id"], "axiom-team", expected_access_policy="private"
        )
        self.assertEqual(second["jobId"], first["jobId"])
        self.assertTrue(second["deduplicated"])

        job = self.client.get_job(first["jobId"])
        self.assertEqual(job["status"], "blocked")
        self.assertEqual(job["stage"], "queued")
        self.assertIsNone(job["ual"])

    def test_publish_never_claims_a_ual_without_a_node(self) -> None:
        memory = self.client.remember(
            namespace="py-publish",
            type="note",
            title="Publish from Python",
            data={},
        )
        accepted = self.client.publish(
            memory["id"],
            "axiom-team",
            expected_access_policy="private",
            publish_epochs=2,
        )
        self.assertEqual(accepted["status"], "blocked")
        job = self.client.get_job(accepted["jobId"])
        self.assertIsNone(job["ual"])
        self.assertEqual(job["errorCode"], "node_unavailable")

    def test_unreachable_daemon_is_a_transport_error(self) -> None:
        dead = MembridgeClient("http://127.0.0.1:1", "0" * 64, timeout=1.0)
        with self.assertRaises(MembridgeTransportError):
            dead.find()

    def test_structured_errors(self) -> None:
        bad = MembridgeClient(self.client.base_url, "0" * 64)
        with self.assertRaises(MembridgeApiError) as caught:
            bad.find(text="anything")
        self.assertEqual(caught.exception.status, 401)
        self.assertEqual(caught.exception.code, "AUTH_INVALID")

        with self.assertRaises(MembridgeApiError) as caught:
            self.client.remember(
                namespace="py-errors",
                type="note",
                title="bad visibility",
                visibility="published",
                data={},
            )
        self.assertEqual(caught.exception.status, 400)
        self.assertEqual(caught.exception.code, "INVALID_VISIBILITY")

        with self.assertRaises(MembridgeApiError) as caught:
            self.client.get_job("job_missing")
        self.assertEqual(caught.exception.status, 404)
        self.assertEqual(caught.exception.code, "JOB_NOT_FOUND")

    def test_bad_base_url_is_rejected(self) -> None:
        with self.assertRaises(ValueError):
            MembridgeClient("http://10.0.0.1:47192", "token")
        with self.assertRaises(ValueError):
            MembridgeClient("http://127.0.0.1:47192", " ")


if __name__ == "__main__":
    unittest.main()
