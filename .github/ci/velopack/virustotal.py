"""Fetch per-file VirusTotal reports for verified release downloads."""

# Adapted from Solganis/SteamCleaner, copyright (c) 2024-2026 Solganis, MIT (see LICENSE).

import hashlib
import http.client
import json
import re
import secrets
import time
from pathlib import Path
from urllib.parse import urlsplit

API = "https://www.virustotal.com/api/v3"
DIRECT_LIMIT = 32_000_000
NETWORK_ERRORS = (TimeoutError, ConnectionError, http.client.IncompleteRead)


def score(stats: dict[str, int]) -> str:
    """Count malicious and suspicious verdicts, excluding unsupported formats and timeouts."""
    counts = [stats[key] for key in ("malicious", "suspicious", "harmless", "undetected")]
    if any(type(value) is not int or value < 0 for value in counts) or not sum(counts):
        raise ValueError("No usable VirusTotal verdicts")
    return f"{counts[0] + counts[1]}/{sum(counts)}"


def destination(address: str, *, large: bool) -> tuple[str, str]:
    if not isinstance(address, str) or any(ord(char) <= 32 or ord(char) >= 127 for char in address):
        raise ValueError("Invalid VirusTotal URL")
    try:
        target = urlsplit(address)
    except ValueError:
        raise ValueError("Invalid VirusTotal URL") from None
    allowed = {"www.virustotal.com", "virustotal.com"}
    if large:
        allowed.add("bigfiles.virustotal.com")
    host = target.hostname or ""
    if (
        host not in allowed
        or target.netloc.lower() not in {host, f"{host}:443"}
        or target.scheme not in ({"http", "https"} if large else {"https"})
        or target.fragment
        or not target.path.startswith("/")
        or target.path.startswith("//")
    ):
        raise ValueError("Unexpected VirusTotal destination")
    return host, target.path + ("?" + target.query if target.query else "")


class VirusTotal:
    def __init__(self, key: str) -> None:
        if not key:
            raise ValueError("Set the VT_API_KEY Actions secret")
        self.key = key
        self.next_request = 0.0
        self.deadline = time.monotonic() + 1500

    def request(self, endpoint: str, file: Path | None = None) -> dict | None:
        for attempt in range(3):
            # A large upload needs a fresh single-use ticket on each retry.
            address = f"{API}/{endpoint}"
            if file and file.stat().st_size > DIRECT_LIMIT:
                ticket = self.request("files/upload_url")
                if not ticket:
                    raise ValueError("Missing upload ticket")
                address = ticket["data"]
            time.sleep(max(0, self.next_request - time.monotonic()))
            if time.monotonic() >= self.deadline:
                raise TimeoutError("VirusTotal analysis timed out")
            self.next_request = time.monotonic() + 16
            try:
                status, payload = self.exchange(address, file)
            except NETWORK_ERRORS:
                if attempt == 2:
                    raise
                continue
            if status == 200:
                result = json.loads(payload)
                if not isinstance(result, dict) or "data" not in result:
                    raise ValueError("Invalid VirusTotal response")
                return result
            if status == 404 and file is None and re.fullmatch(r"files/[a-f0-9]{64}", endpoint):
                return None
            if status not in {408, 429, 500, 502, 503, 504} or attempt == 2:
                raise RuntimeError(f"VirusTotal returned HTTP {status}")
            if status == 429:
                self.next_request = time.monotonic() + 60
        raise RuntimeError("VirusTotal retries exhausted")

    def exchange(self, address: str, file: Path | None) -> tuple[int, bytes]:
        host, path = destination(address, large=file is not None and file.stat().st_size > DIRECT_LIMIT)
        # VirusTotal can return an HTTP ticket. Always use HTTPS and never follow redirects.
        connection = http.client.HTTPSConnection(host, timeout=90)
        headers = {"x-apikey": self.key}
        try:
            if file is None:
                connection.request("GET", path, headers=headers)
            else:
                boundary = secrets.token_hex(24)
                headers["Content-Type"] = f"multipart/form-data; boundary={boundary}"
                start = (
                    f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="{file.name}"\r\n'
                    "Content-Type: application/octet-stream\r\n\r\n"
                ).encode()
                end = f"\r\n--{boundary}--\r\n".encode()
                headers["Content-Length"] = str(len(start) + file.stat().st_size + len(end))
                with file.open("rb") as stream:
                    connection.request("POST", path, body=start, headers=headers)
                    connection.send(stream)
                    connection.send(end)
            response = connection.getresponse()
            return response.status, response.read()
        finally:
            connection.close()

    def scan(self, directory: Path, hashes: dict[str, str]) -> dict[str, str]:
        for name, digest in hashes.items():
            with (directory / name).open("rb") as stream:
                if hashlib.file_digest(stream, "sha256").hexdigest() != digest:
                    raise ValueError(f"SHA-256 mismatch for {name}")
        scores: dict[str, str] = {}
        pending = {digest: name for name, digest in hashes.items()}
        missing = []
        for digest, name in list(pending.items()):
            report = self.request(f"files/{digest}")
            if report is None:
                missing.append((digest, name))
            elif verdict := file_score(report, digest):
                scores[digest] = verdict
                del pending[digest]

        # Finish every lookup before sending the first file.
        analyses: dict[str, str] = {}
        for digest, name in missing:
            uploaded = self.request("files", directory / name)
            if not uploaded or not re.fullmatch(r"[a-zA-Z0-9_=-]+", uploaded["data"]["id"]):
                raise ValueError("Missing or invalid VirusTotal analysis ID")
            analyses[digest] = uploaded["data"]["id"]

        while pending:
            for digest in list(pending):
                if digest in analyses:
                    analysis = self.request(f"analyses/{analyses[digest]}")
                    if not analysis or analysis["data"]["attributes"]["status"] != "completed":
                        continue
                    if analysis.get("meta", {}).get("file_info", {}).get("sha256", digest) != digest:
                        raise ValueError("Unexpected analysis digest")
                    del analyses[digest]
                report = self.request(f"files/{digest}")
                if report and (verdict := file_score(report, digest)):
                    scores[digest] = verdict
                    del pending[digest]
        return scores


def file_score(report: dict, digest: str) -> str | None:
    attributes = report["data"]["attributes"]
    if attributes["sha256"] != digest:
        raise ValueError("Unexpected VirusTotal report digest")
    stats = attributes.get("last_analysis_stats")
    return score(stats) if stats and any(stats.values()) else None
