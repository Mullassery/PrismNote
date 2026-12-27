"""
PrismNote CLI - Downloads and launches the PrismNote server binary.

The binary comes from the GitHub release with the same version as this
package, for the platforms listed in BINARIES.
"""

from __future__ import annotations

import os
import platform
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
from pathlib import Path

from . import __version__

GITHUB_REPO = "Mullassery/PrismNote"
CACHE_DIR = Path.home() / ".prismnote" / "bin"

# (platform.system(), platform.machine()), lowercased -> release asset.
# Keep in step with .github/workflows/release.yml.
BINARIES = {
    ("darwin", "arm64"): "prismnote-macos-arm64",
    ("darwin", "x86_64"): "prismnote-macos-intel",
    ("linux", "x86_64"): "prismnote-linux-x86_64",
    ("linux", "aarch64"): "prismnote-linux-aarch64",
    ("windows", "amd64"): "prismnote-windows-x86_64.exe",
}


def get_binary_name() -> str | None:
    """Release asset for this machine, or None if there is none."""
    return BINARIES.get((platform.system().lower(), platform.machine().lower()))


def _fail(reason: str) -> None:
    sys.exit(
        f"PrismNote: {reason}\n"
        f"Releases: https://github.com/{GITHUB_REPO}/releases\n"
        f"To build it yourself: https://github.com/{GITHUB_REPO}#installation"
    )


def download_binary(version: str = __version__) -> Path:
    """Path of the server binary for `version`, downloading it if needed."""
    name = get_binary_name()
    if name is None:
        _fail(f"no prebuilt server for {platform.system()} {platform.machine()}.")

    # One folder per version, so upgrading the package upgrades the server.
    binary_path = CACHE_DIR / version / name
    if binary_path.exists():
        return binary_path

    url = f"https://github.com/{GITHUB_REPO}/releases/download/v{version}/{name}"
    print(f"Downloading PrismNote {version} from {url}")
    binary_path.parent.mkdir(parents=True, exist_ok=True)
    # Download beside the target and rename, so an interrupted download is
    # never mistaken for a finished one.
    fd, partial = tempfile.mkstemp(dir=binary_path.parent)
    os.close(fd)
    try:
        urllib.request.urlretrieve(url, partial)  # nosec B310 - hardcoded https://github.com release URL
        os.chmod(partial, 0o755)  # nosec B103 - downloaded launcher must be executable
        os.replace(partial, binary_path)
    except urllib.error.HTTPError as e:
        if e.code == 404:
            _fail(f"release v{version} has no server binary for this platform ({name}).")
        _fail(f"download failed: {e}")
    except OSError as e:
        _fail(f"download failed: {e}")
    finally:
        Path(partial).unlink(missing_ok=True)
    return binary_path


def _requested_port(argv: list[str]) -> int:
    """Port the server will use: --port/-p, else PRISMNOTE_PORT, else 8000.

    The server binary validates its own arguments; this only decides which
    URL to open in the browser, so anything unparseable falls back to 8000.
    """
    port = os.environ.get("PRISMNOTE_PORT") or "8000"
    for i, arg in enumerate(argv):
        if arg in ("--port", "-p") and i + 1 < len(argv):
            port = argv[i + 1]
        elif arg.startswith("--port="):
            port = arg.split("=", 1)[1]
    try:
        return int(port)
    except ValueError:
        return 8000


def main():
    """Main entry point. Arguments are forwarded to the server binary."""
    try:
        args = sys.argv[1:]
        binary_path = download_binary()

        if not any(a in ("-h", "--help", "-V", "--version") for a in args):
            url = f"http://localhost:{_requested_port(args)}"
            print("\n✨ Starting PrismNote...")
            print(f"🌐 Opening {url} in your browser...\n")
            # os.execv replaces this process and kills its threads, so open
            # the browser from a detached helper process instead.
            subprocess.Popen(
                [
                    sys.executable,
                    "-c",
                    f"import time, webbrowser; time.sleep(2); webbrowser.open({url!r})",
                ],
                start_new_session=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )

        # On Windows, exec returns to the shell at once with the server still
        # running behind it, so stay in front and wait instead.
        if os.name == "nt":
            sys.exit(subprocess.call([str(binary_path), *args]))

        # Exec the binary (this replaces the Python process)
        os.execv(str(binary_path), [str(binary_path), *args])
    except Exception as e:
        print(f"Error: {e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
