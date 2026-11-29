<h1 align="center">MyTube</h1>

<p align="center">A YouTube-style home for the videos on your device.</p>

<p align="center">
  <a href="https://github.com/mo1ein/mytube/releases/download/v1.0.1/mytube-1.0.1-macos-arm64.dmg"><img src="https://img.shields.io/badge/macOS-222222?style=for-the-badge&amp;logo=apple&amp;logoColor=white" alt="Download for Apple silicon"></a>
  <a href="#linux"><img src="https://img.shields.io/badge/Linux-FCC624?style=for-the-badge&amp;logo=linux&amp;logoColor=black" alt="Install on Linux"></a>
  <a href="#windows"><img src="https://img.shields.io/badge/Windows-0078D4?style=for-the-badge" alt="Install on Windows"></a>
</p>

<p align="center">
  <a href="#install">Quick install</a> · <a href="docs/guide.md">Features</a>
</p>

[![MyTube walkthrough showing library search, hover previews, filmstrip seeking, the mini player, and chapter selection](docs/media/film-and-music/walkthrough.webp)](docs/media/film-and-music/walkthrough.mp4)

## Features

- Play local videos at source quality with [mpv](https://mpv.io/) and resume where you left off.
- Watch YouTube videos, direct video links, HLS playlists, and RTSP or RTMP streams from **Add source → Add stream link**. Open **Streams** in the sidebar to search and replay saved links, or switch streams from the player’s playlist.
- Search across folders and drives, filter by resolution or duration, and hover over thumbnails to preview clips.
- Pull up on the timeline to find a shot in the filmstrip, or jump straight to an embedded chapter.
- Save videos to Watch Later, organize them into collections, and revisit recent plays with optional local history.
- Let your playlist autoplay while you browse in the mini player.
- Float a video over other apps with picture-in-picture, or switch to music mode to listen.
- Load matching local subtitles or search OpenSubtitles, then show two tracks at once and adjust their timing.
- Tune mpv with a ten-band equalizer, saved audio and video filters, and local Lua scripts.
- Choose from six looks across YouTube, Liquid Glass, and Glass UI (Opaque), each in light and dark.

## Install

**Mac with Apple silicon** — open the DMG and drag MyTube into Applications. It includes everything needed for local playback. [Download for Mac](https://github.com/mo1ein/mytube/releases/download/v1.0.1/mytube-1.0.1-macos-arm64.dmg)

**Command-line install**

```sh
curl -fsSL https://raw.githubusercontent.com/mo1ein/mytube/main/packaging/install.sh -o install-mytube.sh && sh install-mytube.sh
```

### First launch

> On first launch, MyTube looks for videos on mounted local drives. To choose exactly what appears, open **Manage sources** and add a folder or turn off automatic scanning. The catalog, previews, and playback stay local. You can opt to search OpenSubtitles from the player.

