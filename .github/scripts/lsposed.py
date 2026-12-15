# SPDX-License-Identifier: GPL-3.0-only
#
# Copyright (C) 2026 Mercury Li
#
# This program is free software: you can redistribute it and/or modify
# it under the terms of the GNU General Public License version 3 as
# published by the Free Software Foundation.
#
# This program is distributed in the hope that it will be useful,
# but WITHOUT ANY WARRANTY; without even the implied warranty of
# MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
# GNU General Public License for more details.
#
# You should have received a copy of the GNU General Public License
# along with this program. If not, see <https://www.gnu.org/licenses/>.

"""Publish a signed ADBlocker APK to the LSPosed module repository."""

import argparse
import filecmp
import hashlib
import json
import os
import re
import subprocess
from pathlib import Path
from zipfile import ZipFile

SOURCE = "lihenggui/ADBlocker"
PACKAGE = "li.mercury.adblocker"
CATALOG = f"Xposed-Modules-Repo/{PACKAGE}"
RELEASES = f"repos/{CATALOG}/releases"
SIGNER = "eaf493477abe47f3ffefed83c605087a4ecff906ae56d42e724b0c301f00bf1d"


def run(*args, data=None):
    return subprocess.run(args, input=data, check=True, stdout=subprocess.PIPE, text=True).stdout


def api(path, method="GET", **fields):
    args = ["gh", "api", path, "--method", method]
    if fields:
        return json.loads(run(*args, "--input", "-", data=json.dumps(fields)))
    return json.loads(run(*args))


def digest(apk):
    with apk.open("rb") as file:
        return "sha256:" + hashlib.file_digest(file, "sha256").hexdigest()


def verify_apk(apk, tag):
    tools = Path(os.environ["ANDROID_HOME"]) / "build-tools"
    builds = [p for p in tools.iterdir() if re.fullmatch(r"\d+\.\d+\.\d+", p.name)]
    sdk = max(builds, key=lambda p: tuple(map(int, p.name.split("."))))
    signers = run(sdk / "apksigner", "verify", "--print-certs", apk)
    # Build Tools 37 labels signers by signature scheme instead of number.
    if re.findall(r" certificate SHA-256 digest: (\S+)$", signers, re.M) != [SIGNER]:
        raise ValueError("Unexpected ADBlocker signing certificate")

    with ZipFile(apk) as archive:
        props = archive.read("module.prop").decode().splitlines()
        if not archive.read("META-INF/xposed/java_init.list").strip():
            raise ValueError("Missing Xposed entry point")
    codes = [line.removeprefix("versionCode=") for line in props if line.startswith("versionCode=")]
    if len(codes) != 1 or not re.fullmatch(r"[1-9]\d*", codes[0]) or f"version={tag}" not in props:
        raise ValueError("Invalid module version")
    code = int(codes[0])
    manifest = run(sdk / "aapt2", "dump", "badging", apk)
    expected = f"package: name='{PACKAGE}' versionCode='{code}' versionName='{tag[1:]}'"
    if not manifest.startswith(expected):
        raise ValueError("APK package or version does not match the module")
    return code


def prepare(tag):
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError("Expected a stable tag such as v0.1.20")
    source = api(f"repos/{SOURCE}/releases/tags/{tag}")
    if source["tag_name"] != tag or source["draft"] or source["prerelease"] or not source["immutable"]:
        raise ValueError("Expected an immutable stable release")
    apk = Path(f"adblocker-{tag}.apk")
    run("gh", "release", "download", tag, "--repo", SOURCE, "--pattern", apk.name)
    checksum = digest(apk)
    if [a["digest"] for a in source["assets"] if a["name"] == apk.name] != [checksum]:
        raise ValueError("Upstream APK digest mismatch")
    code = verify_apk(apk, tag)

    # A retry from main may run after the next release.
    path = f"fastlane/metadata/android/en-US/changelogs/{code}.txt"
    changes = run(
        "gh",
        "api",
        f"repos/{SOURCE}/contents/{path}?ref={tag}",
        "-H",
        "Accept: application/vnd.github.raw+json",
    ).strip()
    if not changes:
        raise ValueError("Missing release notes")
    notes = f"{changes}\n\n[Upstream release](https://github.com/{SOURCE}/releases/tag/{tag})"
    return dict(version=tag[1:], code=code, checksum=checksum, notes=notes)


def check_asset(release, apk, checksum):
    assets = [(a["name"], a["digest"], a["state"]) for a in release["assets"]]
    if release["prerelease"] or assets != [(apk.name, checksum, "uploaded")]:
        raise ValueError("Conflicting catalog release or APK")


def find_release(tag, code):
    pages = json.loads(run("gh", "api", f"{RELEASES}?per_page=100", "--paginate", "--slurp"))
    releases = [r for page in pages for r in page]
    matches = [r for r in releases if r["tag_name"] == tag]
    if len(matches) > 1:
        raise ValueError(f"Multiple releases for {tag}")
    target = matches[0] if matches else None
    if target and not target["draft"]:
        return target
    # Publishing an older build would make it the latest release.
    for release in releases:
        prefix = release["tag_name"].partition("-")[0]
        if not release["draft"] and prefix.isdecimal() and int(prefix) >= code:
            raise ValueError("A release with the same or a higher version code already exists")
    return target


def publish(version, code, checksum, notes):
    if not api(f"repos/{CATALOG}")["permissions"]["push"]:
        raise ValueError(f"Missing write access to {CATALOG}")
    apk = Path(f"adblocker-v{version}.apk")
    if digest(apk) != checksum:
        raise ValueError("APK changed after verification")
    tag = f"{code}-{version}"
    target = find_release(tag, code)
    if not target:
        target = api(RELEASES, "POST", tag_name=tag, name=version, body=notes, draft=True)
    if target["draft"]:
        if target["prerelease"] or target["name"] != version or target["body"] != notes:
            raise ValueError(f"Conflicting draft for {tag}")
        endpoint = f"{RELEASES}/{target['id']}"
        if not target["assets"]:
            run("gh", "release", "upload", tag, apk.name, "--repo", CATALOG)
            target = api(endpoint)
        check_asset(target, apk, checksum)
        target = api(endpoint, "PATCH", draft=False, make_latest="true")

    check_asset(target, apk, checksum)
    if target["draft"] or target["tag_name"] != tag:
        raise ValueError("Expected the published catalog release")
    run("gh", "release", "download", tag, "--repo", CATALOG, "--pattern", apk.name, "--dir", "published")
    if not filecmp.cmp(apk, Path("published") / apk, shallow=False):
        raise ValueError("Published APK differs from the signed upstream APK")
    return f"Verified {CATALOG}@{tag} ({checksum})"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True, dest="command")
    commands.add_parser("prepare").add_argument("tag")
    commands.add_parser("publish")
    args = parser.parse_args()
    metadata = Path("release.json")
    if args.command == "prepare":
        metadata.write_text(json.dumps(prepare(args.tag)))
    else:
        print(publish(**json.loads(metadata.read_text())))
