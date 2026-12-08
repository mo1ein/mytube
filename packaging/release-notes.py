"""Render GitHub release notes from the commits between version tags."""

import argparse
import re
import subprocess


VERSION_TAG = re.compile(r"v(\d+)\.(\d+)\.(\d+)(-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?", re.ASCII)
COMMIT_SUBJECT = re.compile(r"([a-z]+)(?:\([^)]+\))?(!)?: (.+)")
HEADINGS = {"feat": "New features", "perf": "Improvements", "fix": "Fixes"}


def git(*args):
    return subprocess.check_output(["git", *args], text=True, encoding="utf-8")


def previous_version_tag(release_ref, version):
    tags = git("tag", "--merged", release_ref, "--list", "v*").splitlines()
    previous = None
    for tag in tags:
        match = VERSION_TAG.fullmatch(tag)
        if match and match[4] is None:
            candidate = tuple(map(int, match.groups()[:3]))
            if candidate < version and (previous is None or candidate > previous[0]):
                previous = (candidate, tag)
    return previous[1] if previous else None


def render_notes(tag, version, repo_url):
    release_ref = f"refs/tags/{tag}"
    previous_tag = previous_version_tag(release_ref, version)
    revisions = f"refs/tags/{previous_tag}..{release_ref}" if previous_tag else release_ref
    commits = git(
        "log",
        "--no-merges",
        "--no-show-signature",
        "--format=%s%x00%(trailers:key=Release-note,valueonly,unfold,separator=%x20)",
        revisions,
    )
    sections = {heading: [] for heading in ("Breaking changes", *HEADINGS.values())}
    for commit in commits.split("\n")[:-1]:
        subject, note = commit.split("\0", 1)
        note = note.strip()
        match = COMMIT_SUBJECT.fullmatch(subject)
        heading = HEADINGS.get(match[1]) if match else None
        if match and match[2]:
            heading = "Breaking changes"
        if note:
            heading = heading or "Improvements"
        if heading:
            message = note or match[3].strip()
            if message.partition(" ")[0].islower():
                message = message[0].upper() + message[1:]
            sections[heading].append(f"- {message}")

    for heading, entries in sections.items():
        if entries:
            print(f"## {heading}\n\n" + "\n".join(entries) + "\n")

    if previous_tag:
        print(f"[Full changelog]({repo_url}/compare/{previous_tag}...{tag})")
    else:
        print(f"[Full commit history]({repo_url}/commits/{tag})")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(
        description="Group feat, perf, and fix commits into release notes. "
        "A Release-note trailer can supply reader-facing wording for any commit."
    )
    parser.add_argument("tag", help="Version tag to publish, such as v1.2.0")
    parser.add_argument("repo_url", help="URL of the GitHub repository")
    args = parser.parse_args()
    version_match = VERSION_TAG.fullmatch(args.tag)
    if version_match is None:
        parser.error(f"expected a version tag such as v1.2.0, got {args.tag!r}")
    render_notes(args.tag, tuple(map(int, version_match.groups()[:3])), args.repo_url.rstrip("/"))
