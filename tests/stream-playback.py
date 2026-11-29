"""Exercise mpv's direct and YouTube playback paths without contacting YouTube."""

from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread


def main():
    share_link = "https://youtu.be/sPGzM3ktJVE?si=ohA1lpyGLOYhbmLK"
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        subprocess.run([
            "ffmpeg", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=10",
            "-f", "lavfi", "-i", "sine=frequency=440", "-t", "2", "-c:v", "libx264",
            "-g", "10", "-c:a", "aac", "-movflags", "+faststart", root / "clip.mp4",
        ], check=True)
        subprocess.run([
            "ffmpeg", "-v", "error", "-i", root / "clip.mp4", "-c", "copy",
            "-hls_time", "1", "-hls_list_size", "0", root / "clip.m3u8",
        ], check=True)
        subprocess.run([
            "ffmpeg", "-v", "error", "-i", root / "clip.mp4",
            "-an", "-c:v", "copy", root / "video.mp4",
            "-vn", "-c:a", "copy", root / "audio.m4a",
        ], check=True)
        extractor = root / "fixture, yt-dlp"
        extractor.write_text(
            "#!/usr/bin/env python3\n"
            "import json, os, sys\n"
            "with open(os.environ['EXTRACTOR_CALLS'], 'a') as log:\n"
            "    print(json.dumps(sys.argv[1:]), file=log)\n"
            "print(os.environ['EXTRACTOR_RESULT'])\n"
        )
        extractor.chmod(0o755)
        calls = root / "calls.jsonl"
        with ThreadingHTTPServer(("127.0.0.1", 0), partial(SimpleHTTPRequestHandler, directory=tmp)) as server:
            Thread(target=server.serve_forever, daemon=True).start()
            base = f"http://127.0.0.1:{server.server_port}"
            result = {"title": "Fixture", "duration": 2, "requested_formats": [
                {"format_id": "v", "url": base + "/video.mp4", "vcodec": "h264", "acodec": "none"},
                {"format_id": "a", "url": base + "/audio.m4a", "vcodec": "none", "acodec": "aac"},
            ]}
            for link in (base + "/clip.mp4", base + "/clip.m3u8", share_link):
                env = dict(os.environ, MYTUBE_YT_DLP=str(extractor), MYTUBE_QJS=str(extractor),
                           EXTRACTOR_RESULT=json.dumps(result),
                           EXTRACTOR_CALLS=str(calls), MYTUBE_TEST_STREAM_URL=link, MYTUBE_TEST_EXPECT_AUDIO="1")
                subprocess.run(["cargo", "test", "--locked", "native_network_stream_decodes_video",
                                "--", "--ignored"], env=env, check=True)
            server.shutdown()
        invocations = [json.loads(line) for line in calls.read_text().splitlines()]
        assert len(invocations) == 1 and invocations[0][-1] == share_link, invocations
        args = invocations[0]
        assert args[args.index("--js-runtimes") + 1] == f"quickjs:{extractor}", args
        if sys.platform == "darwin":
            extractor.write_text("#!/bin/sh\necho 'ERROR: [youtube] Sign in to confirm you are not a bot' >&2\nexit 1\n")
            subprocess.run(["cargo", "test", "--locked", "youtube_sign_in_reaches_player_state", "--", "--ignored"],
                           env=dict(os.environ, MYTUBE_YT_DLP=str(extractor)), check=True)


if __name__ == "__main__":
    main()
