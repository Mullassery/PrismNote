"""Tests for the launcher that downloads and starts the server binary."""

import io
import re
import urllib.error
from pathlib import Path

import pytest

import prismnote
from prismnote import _cli

ROOT = Path(__file__).resolve().parent.parent


@pytest.fixture(autouse=True)
def fake_machine(monkeypatch, tmp_path):
    monkeypatch.setattr(_cli, "CACHE_DIR", tmp_path)
    monkeypatch.setattr(_cli.platform, "system", lambda: "Linux")
    monkeypatch.setattr(_cli.platform, "machine", lambda: "x86_64")


def test_every_version_number_agrees():
    # The launcher downloads release v<package version>, built from Cargo.toml.
    for path in ("pyproject.toml", "python/pyproject.toml", "Cargo.toml"):
        version = re.search(r'^version = "(.+)"', (ROOT / path).read_text(), re.MULTILINE).group(1)
        assert version == prismnote.__version__, path


def test_release_workflow_builds_every_binary():
    workflow = (ROOT / ".github/workflows/release.yml").read_text()
    assert set(re.findall(r"asset: (\S+)", workflow)) == set(_cli.BINARIES.values())


def test_downloads_the_package_version_once(monkeypatch):
    urls = []

    def fetch(url, dest):
        urls.append(url)
        Path(dest).write_bytes(b"server")

    monkeypatch.setattr(_cli.urllib.request, "urlretrieve", fetch)
    path = _cli.download_binary()
    assert _cli.download_binary() == path
    assert path.read_bytes() == b"server"
    assert len(urls) == 1
    assert urls[0].endswith(f"/v{prismnote.__version__}/prismnote-linux-x86_64")

    assert _cli.download_binary("9.9.9") != path


def test_a_failed_download_leaves_nothing_behind(monkeypatch, tmp_path):
    def fetch(url, dest):
        Path(dest).write_bytes(b"half")
        raise urllib.error.HTTPError(url, 404, "Not Found", {}, io.BytesIO())

    monkeypatch.setattr(_cli.urllib.request, "urlretrieve", fetch)
    with pytest.raises(SystemExit, match="no server binary for this platform"):
        _cli.download_binary()
    assert [p for p in tmp_path.rglob("*") if p.is_file()] == []


def test_unsupported_machine_is_reported(monkeypatch):
    monkeypatch.setattr(_cli.platform, "machine", lambda: "armv7l")
    with pytest.raises(SystemExit, match="no prebuilt server for Linux armv7l"):
        _cli.download_binary()
