#!/usr/bin/env python3
# Copyright (C) 2026 My-Responsitories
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
"""Verify that R8 preserved the libxposed entry points in a built APK."""

import argparse
import glob
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

XPOSED_INIT = "META-INF/xposed/java_init.list"
XPOSED_MODULE = "Lio/github/libxposed/api/XposedModule;"
ON_PACKAGE_READY_SIG = "(Lio/github/libxposed/api/XposedModuleInterface$PackageReadyParam;)V"
HOOKER_IFACE = "Lio/github/libxposed/api/XposedInterface$Hooker;"
INTERCEPT_SIG = "(Lio/github/libxposed/api/XposedInterface$Chain;)Ljava/lang/Object;"


def find_dexdump(explicit: str | None) -> str:
    if explicit:
        return explicit
    on_path = shutil.which("dexdump")
    if on_path:
        return on_path
    for env in ("ANDROID_HOME", "ANDROID_SDK_ROOT"):
        root = os.environ.get(env)
        if not root:
            continue
        matches = sorted(glob.glob(os.path.join(root, "build-tools", "*", "dexdump*")))
        if matches:
            return matches[-1]
    raise SystemExit("error: dexdump not found on PATH or under ANDROID_HOME/ANDROID_SDK_ROOT")


def parse_classes(dexdump_out: str) -> dict[str, dict]:
    classes: dict[str, dict] = {}
    current: dict | None = None
    section: str | None = None
    method: dict | None = None

    for line in dexdump_out.splitlines():
        if m := re.match(r"^\s*Class descriptor\s*:\s*'([^']+)'", line):
            current = {"access": "", "super": "", "interfaces": set(), "direct": [], "virtual": []}
            classes[m.group(1)] = current
            section = None
            method = None
            continue
        if current is None:
            continue
        if section is None:
            if m := re.match(r"^\s*Access flags\s*:\s*(.+)$", line):
                current["access"] = m.group(1)
            elif m := re.match(r"^\s*Superclass\s*:\s*'([^']+)'", line):
                current["super"] = m.group(1)
            elif line.strip() == "Interfaces        -":
                section = "interfaces"
            elif line.strip() == "Direct methods    -":
                section = "direct"
            elif line.strip() == "Virtual methods   -":
                section = "virtual"
            continue
        if section == "interfaces":
            if m := re.match(r"^\s*#\d+\s*:\s*'([^']+)'", line):
                current["interfaces"].add(m.group(1))
            elif line.strip() in ("Static fields     -", "Instance fields   -", "Direct methods    -", "Virtual methods   -"):
                section = "direct" if "Direct" in line else ("virtual" if "Virtual" in line else "fields")
            continue
        if line.strip() == "Virtual methods   -":
            section = "virtual"
            method = None
            continue
        if line.strip() == "Direct methods    -":
            section = "direct"
            method = None
            continue
        if line.strip().startswith("source_file_idx"):
            section = None
            method = None
            continue
        if section in ("direct", "virtual"):
            if re.match(r"^\s*#\d+\s*:", line):
                method = {"name": "", "type": "", "access": ""}
                current[section].append(method)
            elif method is not None:
                if m := re.match(r"^\s*name\s*:\s*'([^']+)'", line):
                    method["name"] = m.group(1)
                elif m := re.match(r"^\s*type\s*:\s*'([^']+)'", line):
                    method["type"] = m.group(1)
                elif m := re.match(r"^\s*access\s*:\s*(.+)$", line):
                    method["access"] = m.group(1)
    return classes


def has_method(methods: list[dict], name: str, sig: str) -> bool:
    return any(m["name"] == name and m["type"] == sig and "PUBLIC" in m["access"] for m in methods)


def check_apk(apk_path: str, dexdump: str) -> list[str]:
    errors: list[str] = []
    with zipfile.ZipFile(apk_path) as zf:
        if XPOSED_INIT not in zf.namelist():
            return [f"{apk_path}: missing {XPOSED_INIT}"]
        raw_init = zf.read(XPOSED_INIT).decode("utf-8", errors="replace")
        entries = [
            ln.strip() for ln in raw_init.splitlines() if ln.strip() and not ln.strip().startswith("#")
        ]
        if not entries:
            return [f"{apk_path}: {XPOSED_INIT} is empty"]
        dex_names = sorted(n for n in zf.namelist() if re.fullmatch(r"classes\d*\.dex", n))
        if not dex_names:
            return [f"{apk_path}: no classes*.dex found"]
        classes: dict[str, dict] = {}
        with tempfile.TemporaryDirectory() as td:
            for name in dex_names:
                dest = zf.extract(name, td)
                out = subprocess.check_output([dexdump, dest], text=True, errors="replace")
                classes.update(parse_classes(out))

    for entry in entries:
        desc = "L" + entry.replace(".", "/") + ";"
        info = classes.get(desc)
        if info is None:
            errors.append(f"{apk_path}: entry class {entry} ({desc}) missing from dex")
            continue
        if "PUBLIC" not in info["access"]:
            errors.append(f"{apk_path}: entry class {desc} is not public ({info['access']})")
        if info["super"] != XPOSED_MODULE:
            errors.append(f"{apk_path}: entry class {desc} extends {info['super']}, expected {XPOSED_MODULE}")
        if not has_method(info["direct"], "<init>", "()V"):
            errors.append(f"{apk_path}: entry class {desc} missing public <init>()V")
        if not has_method(info["virtual"], "onPackageReady", ON_PACKAGE_READY_SIG):
            errors.append(f"{apk_path}: entry class {desc} missing public onPackageReady{ON_PACKAGE_READY_SIG}")

    hookers = [desc for desc, info in classes.items() if HOOKER_IFACE in info["interfaces"]]
    if not hookers:
        errors.append(f"{apk_path}: no class implements {HOOKER_IFACE}")
    for desc in sorted(hookers):
        if not has_method(classes[desc]["virtual"], "intercept", INTERCEPT_SIG):
            errors.append(f"{apk_path}: hooker {desc} missing public intercept{INTERCEPT_SIG}")

    if not errors:
        print(f"ok    {apk_path}: Xposed entries={entries}, hookers={sorted(hookers)}")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dexdump", help="Path to the Android SDK dexdump binary")
    parser.add_argument("apks", nargs="+", help="APK or .apk.zip files to inspect")
    args = parser.parse_args()

    dexdump = find_dexdump(args.dexdump)
    errors: list[str] = []
    for apk in args.apks:
        errors.extend(check_apk(apk, dexdump))
    for err in errors:
        print(f"error: {err}", file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    raise SystemExit(main())
