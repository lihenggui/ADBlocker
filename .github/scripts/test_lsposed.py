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

import json
import os
import unittest
from contextlib import chdir
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from zipfile import ZipFile

import lsposed


class ReleaseSync(unittest.TestCase):
    def setUp(self):
        root = self.enterContext(TemporaryDirectory())
        self.enterContext(chdir(root))
        self.enterContext(patch.dict(os.environ, ANDROID_HOME=root))
        self.api = self.enterContext(patch.object(lsposed, "api"))
        self.run = self.enterContext(patch.object(lsposed, "run"))
        self.apk = Path("adblocker-v0.1.20.apk")
        with ZipFile(self.apk, "w") as archive:
            archive.writestr("module.prop", "version=v0.1.20\nversionCode=21\n")
            archive.writestr("META-INF/xposed/java_init.list", "entry")
        self.asset = dict(name=self.apk.name, digest=lsposed.digest(self.apk), state="uploaded")
        self.source = dict(
            tag_name="v0.1.20", immutable=True, draft=False, prerelease=False, assets=[self.asset]
        )
        self.release = dict(
            id=1,
            tag_name="21-0.1.20",
            name="0.1.20",
            body="Notes",
            draft=False,
            prerelease=False,
            assets=[self.asset],
        )
        self.access = {"permissions": {"push": True}}

    def test_rejects_invalid_tags_before_downloading(self):
        for tag in ("main", "v1.0.0-beta", "v1.0", "v../1.0.0"):
            with self.subTest(tag=tag), self.assertRaisesRegex(ValueError, "stable tag"):
                lsposed.prepare(tag)
        self.api.assert_not_called()
        self.run.assert_not_called()

    def test_requires_a_stable_immutable_release_and_matching_digest(self):
        for change in (
            dict(immutable=False),
            dict(prerelease=True),
            dict(draft=True),
            dict(tag_name="v1.0.0"),
            dict(assets=[dict(self.asset, digest="wrong")]),
        ):
            self.api.return_value = dict(self.source, **change)
            with (
                self.subTest(change=change),
                self.assertRaisesRegex(ValueError, "immutable|digest mismatch"),
            ):
                lsposed.prepare("v0.1.20")

    def test_checks_signer_and_manifest_against_embedded_module(self):
        Path("build-tools/36.0.0").mkdir(parents=True)
        self.api.return_value = self.source
        cert = f" certificate SHA-256 digest: {lsposed.SIGNER}\n"
        manifest = "package: name='li.mercury.adblocker' versionCode='21' versionName='0.1.20'"
        for label in ("Signer #1", "V2 Signer:"):
            with self.subTest(label=label):
                self.run.side_effect = ["", label + cert, manifest, "Changes"]
                result = lsposed.prepare("v0.1.20")
                self.assertEqual(result["code"], 21)
                self.assertIn("changelogs/21.txt?ref=v0.1.20", self.run.call_args.args[2])
                self.assertEqual(
                    result["notes"],
                    "Changes\n\n[Upstream release](https://github.com/lihenggui/ADBlocker/releases/tag/v0.1.20)",
                )
        self.run.side_effect = ["", "V2 Signer:" + cert, manifest.replace("21", "22")]
        with self.assertRaisesRegex(ValueError, "APK package or version"):
            lsposed.prepare("v0.1.20")

    def test_requires_exactly_one_trusted_signer(self):
        Path("build-tools/37.0.0").mkdir(parents=True)
        trusted = f"Signer #1 certificate SHA-256 digest: {lsposed.SIGNER}\n"
        other = f"V2 Signer: certificate SHA-256 digest: {'0' * 64}\n"
        for output in ("", other, trusted + other):
            with self.subTest(output=output), self.assertRaisesRegex(ValueError, "signing certificate"):
                self.run.return_value = output
                lsposed.verify_apk(self.apk, "v0.1.20")

    def publish(self, pages, *responses, downloaded=None):
        self.api.side_effect = [self.access, *responses]
        self.run.return_value = json.dumps(pages)
        Path("published").mkdir()
        (Path("published") / self.apk).write_bytes(
            self.apk.read_bytes() if downloaded is None else downloaded
        )
        lsposed.publish("0.1.20", 21, self.asset["digest"], "Notes")

    def test_creates_a_draft_then_checks_the_upload_before_publishing(self):
        empty = dict(self.release, draft=True, assets=[])
        self.publish([[]], empty, dict(self.release, draft=True), self.release)
        self.assertEqual(
            [c.args[1:3] for c in self.run.call_args_list[1:]],
            [("release", "upload"), ("release", "download")],
        )
        self.assertEqual(self.api.call_args_list[1].kwargs["tag_name"], "21-0.1.20")
        self.assertTrue(self.api.call_args_list[1].kwargs["draft"])
        self.api.assert_called_with(f"{lsposed.RELEASES}/1", "PATCH", draft=False, make_latest="true")

    def test_resumes_an_uploaded_draft_without_replacing_the_apk(self):
        self.publish([[dict(self.release, draft=True)]], self.release)
        self.assertEqual(self.api.call_count, 2)
        self.assertEqual(self.run.call_count, 2)
        self.assertEqual(self.run.call_args.args[2], "download")

    def test_retry_of_a_published_version_only_verifies_the_file(self):
        self.publish([[dict(self.release, tag_name="22-0.1.21")], [self.release]])
        self.api.assert_called_once()
        self.assertEqual(self.run.call_count, 2)
        self.assertEqual(self.run.call_args.args[2], "download")

    def test_rejects_a_different_download(self):
        with self.assertRaisesRegex(ValueError, "differs"):
            self.publish([[self.release]], downloaded=b"different")

    def test_read_only_access_cannot_publish(self):
        self.access["permissions"]["push"] = False
        with self.assertRaisesRegex(ValueError, "Missing write access"):
            self.publish([[]])
        self.run.assert_not_called()

    def test_changed_apk_never_reaches_the_catalog(self):
        self.apk.write_bytes(b"changed after verification")
        with self.assertRaisesRegex(ValueError, "changed after verification"):
            self.publish([[]])
        self.run.assert_not_called()

    def test_refuses_newer_or_conflicting_releases_without_writing(self):
        for conflict in (
            dict(self.release, tag_name="21-0.2.0"),
            dict(self.release, tag_name="22-0.1.21"),
            dict(self.release, draft=True, body="other notes"),
            dict(self.release, prerelease=True),
            dict(self.release, assets=[]),
        ):
            with (
                self.subTest(conflict=conflict),
                self.assertRaisesRegex(ValueError, "already exists|Conflicting"),
            ):
                self.api.return_value = self.access
                self.run.return_value = json.dumps([[conflict]])
                lsposed.publish("0.1.20", 21, self.asset["digest"], "Notes")
            self.api.assert_called_once_with(f"repos/{lsposed.CATALOG}")
            self.run.assert_called_once()
            self.api.reset_mock()
            self.run.reset_mock()

    def test_wrong_upload_digest_leaves_the_draft_unpublished(self):
        draft = dict(self.release, draft=True)
        bad = dict(draft, assets=[dict(self.asset, digest="wrong")])
        with self.assertRaisesRegex(ValueError, "Conflicting"):
            self.publish([[dict(draft, assets=[])]], bad)
        self.api.assert_called_with(f"{lsposed.RELEASES}/1")
        self.assertEqual(self.run.call_args.args[2], "upload")
