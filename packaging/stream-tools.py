"""Stage verified YouTube playback tools for the Unix installers."""

import hashlib
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory


def stage_tools(platform, destination):
    ytdlp = "https://github.com/yt-dlp/yt-dlp/releases/download/2026.11.23"
    quickjs = "https://github.com/quickjs-ng/quickjs/releases/download/v0.18.0"
    runtimes = {
        "macos-arm64": ("darwin-arm64", "91fe89916d3b0a6c01c4dc8382a99c3c1fd91ecfc214aa81ca051902bcce590d"),
        "linux-amd64": ("linux-x86_64", "85ded23b9fabe8c1644fc40a8d2bbdd71157affcbd807359c618cc717ee24d7d"),
        "linux-arm64": ("linux-aarch64", "2c005c7171424a598d31c53c8dc4a0ae2e4958eb6fbb37908c885a307c78187c"),
        "linux-armhf": ("linux-armv7", "4bbc426083b4a31f35cbb9471ce6138a8d8db8efdfce15b596597ad60ddd79ac"),
        "linux-i386": ("linux-x86", "6e4e46849f6450a0afc572b8d10a0178d70040314f39669ca98ca8e95f114648"),
        "linux-riscv64": ("linux-riscv64", "8f984e2eda62c07a6d40538b49329f3a21b187ceb34154b7541c8b75fd47f44b"),
    }
    runtime, digest = runtimes[platform]
    tools = [("qjs", f"{quickjs}/qjs-{runtime}", digest)]
    if platform == "macos-arm64":
        tools.append(("yt-dlp", f"{ytdlp}/yt-dlp_macos", "57654854886d0398a798895aadf5173e2749fbb5e249b9f3728022ab376e11fb"))
    else:
        tools.append(("yt-dlp", f"{ytdlp}/yt-dlp", "e8665ed64d6b9172773e812f891fb707a0cb1ee8d9ef4fc1acb00cabee4c5256"))
    destination.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=destination) as tmp:
        for name, url, sha256 in tools:
            file = Path(tmp) / name
            subprocess.run(["curl", "-fsSL", "--retry", "2", "-o", file, url], check=True)
            if hashlib.sha256(file.read_bytes()).hexdigest() != sha256:
                raise ValueError(f"Checksum mismatch for {name}")
            file.chmod(0o755)
            file.replace(destination / name)


if __name__ == "__main__":
    stage_tools(sys.argv[1], Path(sys.argv[2]))
