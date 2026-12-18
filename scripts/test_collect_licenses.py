#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Small provenance fixtures; no Cargo/Git/network process is executed."""
import contextlib
import io
import json
from pathlib import Path
import shutil
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import urllib.error
import zipfile

import collect_licenses as collector


REVISION = "0123456789abcdef0123456789abcdef01234567"


class LicenseProvenanceTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.checkout = self.root / "checkout"
        self.package = self.checkout / "crates" / "fixture"
        self.package.mkdir(parents=True)
        (self.checkout / ".git").mkdir()
        (self.checkout / ".git" / "HEAD").write_text(REVISION + "\n", encoding="ascii")
        (self.checkout / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["crates/*"]\n[workspace.package]\nlicense = "MIT"\n', encoding="utf-8")
        (self.package / "Cargo.toml").write_text(
            '[package]\nname = "fixture"\nversion = "1.0.0"\nlicense.workspace = true\n', encoding="utf-8")
        self.mit = ("Copyright 2026 Example\n\n" + collector.MIT_BODY + "\n").encode()
        (self.checkout / "LICENSE").write_bytes(self.mit)
        # A separate third-party notice must not be substituted for root MIT.
        (self.package / "LICENSE-Valve").write_text("Copyright Valve\nBSD-3-Clause fixture\n", encoding="utf-8")
        self.source = f"git+https://github.com/example/project?rev={REVISION}#{REVISION}"

    def run_collector(self, source=None, *, path=False, repository=None, fetch_missing=False, packages=None):
        project = self.root / "isolated-inventory"
        metadata = self.root / "metadata.json"
        metadata.write_text(json.dumps({"workspace_members": [], "packages": packages or [{
            "id": "fixture-id", "name": "fixture", "version": "1.0.0", "license": "MIT",
            "repository": repository, "authors": [], "source": None if path else (source or self.source),
            "manifest_path": str(self.package / "Cargo.toml"), "license_file": None,
        }]}), encoding="utf-8")
        aar = self.root / "loader.aar"
        with zipfile.ZipFile(aar, "w") as archive:
            archive.writestr("META-INF/LICENSE", "Apache-2.0 fixture\n")
        arguments = ["collect_licenses.py", "--metadata", str(metadata), "--loader-aar", str(aar), "--project-root", str(project)]
        if fetch_missing:
            arguments.append("--fetch-missing")
        code = 0
        with patch("sys.argv", arguments), contextlib.redirect_stdout(io.StringIO()):
            try:
                collector.main()
            except SystemExit as error:
                code = error.code
        report = json.loads((project / "third_party" / "dependencies.json").read_text(encoding="utf-8"))
        return code, report, project

    def test_git_revision_and_explicit_workspace_mit_preserve_valve_notice(self):
        code, report, project = self.run_collector()
        self.assertEqual(code, 0)
        dependency = report["dependencies"][0]
        self.assertNotIn("crate_url", dependency)
        self.assertEqual(dependency["source_revision"], REVISION)
        provenance = dependency["source_provenance"]
        self.assertTrue(provenance["head_matches_cargo_source"])
        self.assertEqual(provenance["package_path_in_checkout"], "crates/fixture")
        self.assertEqual(provenance["workspace_license_inheritance"]["workspace_license"], "MIT")
        self.assertTrue(any(notice["source_path"] == "LICENSE-Valve" for notice in dependency["notices"]))
        inherited = next(notice for notice in dependency["notices"] if "inherited" in notice["origin"])
        self.assertEqual((project / inherited["path"]).read_bytes(), self.mit)
        self.assertFalse(any("published crate" in notice["origin"] for notice in dependency["notices"]))
        self.assertNotIn(str(self.checkout), json.dumps(report))

    def test_head_mismatch_is_missing_and_does_not_claim_inherited_license(self):
        (self.checkout / ".git" / "HEAD").write_text("f" * 40, encoding="ascii")
        code, report, _ = self.run_collector()
        self.assertEqual(code, 2)
        dependency = report["dependencies"][0]
        self.assertFalse(dependency["source_provenance"]["head_matches_cargo_source"])
        self.assertTrue(any("Git HEAD" in item for item in report["missing_license_texts"]))
        self.assertFalse(any("inherited" in notice["origin"] for notice in dependency["notices"]))

    def test_root_mit_is_not_guessed_without_explicit_inheritance(self):
        (self.package / "Cargo.toml").write_text(
            '[package]\nname = "fixture"\nversion = "1.0.0"\nlicense = "MIT"\n', encoding="utf-8")
        code, report, _ = self.run_collector()
        self.assertEqual(code, 2)
        self.assertIsNone(report["dependencies"][0]["source_provenance"]["workspace_license_inheritance"])

    def test_mit_metadata_and_filename_are_not_license_text_proof(self):
        (self.checkout / "LICENSE").write_text("MIT, see somewhere else", encoding="utf-8")
        code, report, _ = self.run_collector()
        self.assertEqual(code, 2)
        self.assertTrue(report["missing_license_texts"])

    def test_path_dependency_is_honest_about_missing_cargo_revision(self):
        code, report, _ = self.run_collector(path=True)
        self.assertEqual(code, 0)
        dependency = report["dependencies"][0]
        self.assertNotIn("crate_url", dependency)
        self.assertEqual(dependency["source"], "local path dependency")
        self.assertIsNone(dependency["source_provenance"]["head_matches_cargo_source"])
        self.assertTrue(dependency["source_provenance"]["workspace_license_inheritance"])

    def test_registry_notice_origin_and_crate_url_are_backward_compatible(self):
        (self.package / "LICENSE").write_bytes(self.mit)
        code, report, project = self.run_collector(source="registry+https://github.com/rust-lang/crates.io-index")
        self.assertEqual(code, 0)
        dependency = report["dependencies"][0]
        self.assertEqual(dependency["source"], "Cargo dependency graph")
        self.assertEqual(dependency["crate_url"], "https://crates.io/crates/fixture/1.0.0")
        self.assertNotIn("source_provenance", dependency)
        self.assertTrue(all(notice["origin"] == "published crate archive" for notice in dependency["notices"]))
        notice = next(notice for notice in dependency["notices"] if notice["source_path"] == "LICENSE")
        self.assertEqual(notice["path"], "third_party/cargo/fixture-1.0.0/crate/LICENSE")
        self.assertEqual((project / notice["path"]).read_bytes(), self.mit)

    def test_pinned_standard_texts_and_lockfile_checksums(self):
        root = collector.STANDARD_ROOT
        raw = (root / "provenance.json").read_bytes()
        self.assertEqual(collector.sha256(raw), collector.STANDARD_PROVENANCE_SHA256)
        index = json.loads(raw)
        self.assertEqual({(p["name"], p["version"]) for p in index["packages"].values()},
                         collector.STANDARD_TARGETS)
        lockfile = root.parents[1] / "Cargo.lock"
        lock = collector.tomllib.loads(lockfile.read_text(encoding="utf-8"))
        for pin in index["packages"].values():
            locked = [p for p in lock["package"] if p["name"] == pin["name"]
                      and p["version"] == pin["version"] and p.get("source") == index["source"]]
            self.assertEqual([p["checksum"] for p in locked], [pin["archive_sha256"]])
            body = (root / (pin["license"] + ".txt")).read_bytes()
            self.assertEqual(collector.sha256(body), index["texts"][pin["license"]]["sha256"])

    def fixture_standard(self):
        """Create an independent registry/cache layout and a test-only trust pin."""
        standard = self.root / "standards"
        shutil.copytree(collector.STANDARD_ROOT, standard)
        index = json.loads((standard / "provenance.json").read_bytes())
        key = "oboe-0.6.1"
        pin = index["packages"][key]
        package = {k: pin[k] for k in ("name", "version", "repository", "license")}
        package["authors"] = pin["credited_authors"]
        manifest = ("[package]\n" + "\n".join(f"{k} = {json.dumps(v)}" for k,v in package.items())).encode()
        source = self.root / "registry" / "src" / "fixture" / key
        source.mkdir(parents=True)
        (source / "Cargo.toml").write_bytes(manifest)
        (source / ".cargo_vcs_info.json").write_text(json.dumps({
            "git": {"sha1": pin["revision"]}, "path_in_vcs": pin["path_in_vcs"]}), encoding="utf-8")
        archive = self.root / "registry" / "cache" / "fixture" / f"{key}.crate"
        archive.parent.mkdir(parents=True)
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(source, arcname=key)
        pin["archive_sha256"] = collector.sha256(archive.read_bytes())
        pin["manifest_sha256"] = collector.sha256(manifest)
        proof = json.dumps(index).encode()
        (standard / "provenance.json").write_bytes(proof)
        for name, value in [("STANDARD_ROOT", standard), ("STANDARD_PROVENANCE_SHA256", collector.sha256(proof))]:
            scope = patch.object(collector, name, value)
            scope.start()
            self.addCleanup(scope.stop)
        package.update(id="pinned-fixture", source=index["source"], manifest_path=str(source / "Cargo.toml"))
        return package, source, archive, standard

    def test_standard_license_is_offline_and_labelled_separately(self):
        package, _, _, standard = self.fixture_standard()
        with patch.object(collector, "request", side_effect=AssertionError("unexpected network request")):
            code, report, project = self.run_collector(packages=[package], fetch_missing=True)
        self.assertEqual(code, 0)
        dep = report["dependencies"][0]
        self.assertFalse(dep["standard_license_provenance"]["package_license_file_found"])
        self.assertEqual(len(dep["notices"]), 2)
        license_record, credits = dep["notices"]
        self.assertEqual(license_record["origin"], "official standard license text")
        self.assertEqual((project / license_record["path"]).read_bytes(), (standard / "Apache-2.0.txt").read_bytes())
        self.assertIn("Package authors:", (project / credits["path"]).read_text(encoding="utf-8"))
        self.assertNotIn(str(self.root), json.dumps(report))

    def test_standard_license_rejects_mismatches_and_stale_outputs(self):
        package, source, archive, standard = self.fixture_standard()
        self.assertEqual(self.run_collector(packages=[package])[0], 0)
        def verify_rejected(candidate):
            code, report, _ = self.run_collector(packages=[candidate])
            self.assertEqual(code, 2)
            self.assertTrue(report["missing_license_texts"])
            self.assertFalse(report["dependencies"][0]["notices"])
            self.assertNotIn("standard_license_provenance", report["dependencies"][0])
        for key, bad in [("version", "0.6.2"), ("source", "registry+https://example.org"),
                         ("license", "MIT"), ("checksum", "0" * 64), ("repository", "https://example.org"),
                         ("authors", ["changed"]), ("license_file", "missing.txt")]:
            with self.subTest(key=key):
                verify_rejected({**package, key: bad})
        for file in (archive, source / "Cargo.toml", source / ".cargo_vcs_info.json",
                     standard / "provenance.json", standard / "Apache-2.0.txt"):
            with self.subTest(file=file.name):
                saved = file.read_bytes()
                file.write_bytes(saved + b"\n")
                verify_rejected(package)
                file.write_bytes(saved)
        archive.unlink()
        verify_rejected(package)

    def test_standard_license_preserves_other_missing_entries(self):
        package, _, _, _ = self.fixture_standard()
        unknown = {**package, "name": "unreviewed-crate", "id": "other-id"}
        code, report, _ = self.run_collector(packages=[package, unknown])
        self.assertEqual(code, 2)
        self.assertEqual(len(report["missing_license_texts"]), 1)
        self.assertIn("unreviewed-crate", report["missing_license_texts"][0])
        self.assertTrue(report["dependencies"][0]["standard_license_provenance"])

    def test_symbolic_packed_head_is_resolved_without_git_execution(self):
        (self.checkout / ".git" / "HEAD").write_text("ref: refs/heads/main\n", encoding="ascii")
        (self.checkout / ".git" / "packed-refs").write_text(f"# pack-refs\n{REVISION} refs/heads/main\n", encoding="ascii")
        context = collector.source_context({"source": self.source}, self.package)
        self.assertTrue(context["verified"])

    def external_fixture(self):
        asset = self.checkout / "alvr/graphics/resources/Ubuntu-Medium.ttf"
        asset.parent.mkdir(parents=True)
        asset.write_bytes(b"font fixture bytes")
        folder = self.root / "external-notices"
        folder.mkdir()
        notices = []
        for filename in ("Ubuntu-Font-Licence-1.0.txt", "Ubuntu-Medium-attribution.txt"):
            data = ("fixture notice " + filename).encode()
            (folder / filename).write_bytes(data)
            notices.append({"path": filename, "sha256": collector.sha256(data),
                            "source_url": "https://example.org/pinned/" + filename})
        manifest = {"schema_version": 1, "source_repository": "https://github.com/example/project",
            "source_revision": REVISION, "entries": [{"id": "alvr-ubuntu-font",
                "source_revision": REVISION, "license": "Ubuntu Font Licence 1.0",
                "assets": [{"path": "alvr/graphics/resources/Ubuntu-Medium.ttf", "sha256": collector.sha256(asset.read_bytes())}],
                "notices": notices}]}
        path = folder / "manifest.json"
        path.write_text(json.dumps(manifest), encoding="utf-8")
        return asset, path

    def test_explicit_external_manifest_requires_matching_notice_and_asset_bytes(self):
        asset, manifest = self.external_fixture()
        context = collector.source_context({"source": self.source}, self.package)
        result = collector.external_notice_bundle("alvr-ubuntu-font", context, manifest,
            self.root / "output/third_party", self.root / "output")
        self.assertTrue(result["status"].startswith("resolved:"))
        self.assertEqual(len(result["notices"]), 2)
        self.assertEqual(result["assets"][0]["sha256"], collector.sha256(asset.read_bytes()))
        asset.write_bytes(b"different font revision")
        rejected = collector.external_notice_bundle("alvr-ubuntu-font", context, manifest,
            self.root / "rejected/third_party", self.root / "rejected")
        self.assertTrue(rejected["status"].startswith("unresolved:"))
        self.assertEqual(rejected["notices"], [])

    def test_external_license_file_tampering_is_not_accepted(self):
        _, manifest = self.external_fixture()
        (manifest.parent / "Ubuntu-Font-Licence-1.0.txt").write_bytes(b"incomplete changed text")
        context = collector.source_context({"source": self.source}, self.package)
        result = collector.external_notice_bundle("alvr-ubuntu-font", context, manifest,
            self.root / "output/third_party", self.root / "output")
        self.assertTrue(result["status"].startswith("unresolved:"))
        self.assertEqual(result["notices"], [])

    def registry_without_bundled_license(self):
        (self.package / "LICENSE-Valve").unlink()
        (self.package / ".cargo_vcs_info.json").write_text(json.dumps({"git": {"sha1": REVISION}}), encoding="utf-8")

    def test_upstream_404_preserves_inventory_with_package_revision_context(self):
        self.registry_without_bundled_license()
        url = f"https://api.github.com/repos/example/project/git/trees/{REVISION}"
        error = urllib.error.HTTPError(url, 404, "Not Found", None, None)
        with patch.object(collector, "request", side_effect=error):
            code, report, project = self.run_collector(
                source="registry+https://github.com/rust-lang/crates.io-index",
                repository="https://github.com/example/project", fetch_missing=True)
        self.assertEqual(code, 2)
        self.assertEqual(report["cargo_package_count"], 1)
        self.assertTrue((project / "THIRD_PARTY.md").is_file())
        failure = next(item for item in report["missing_license_texts"] if "HTTP 404" in item)
        self.assertIn("fixture 1.0.0", failure)
        self.assertIn(REVISION, failure)
        self.assertIn("https://github.com/example/project", failure)

    def test_malformed_upstream_json_is_reported_instead_of_aborting(self):
        self.registry_without_bundled_license()
        with patch.object(collector, "request", return_value=b"not JSON"):
            code, report, _ = self.run_collector(
                source="registry+https://github.com/rust-lang/crates.io-index",
                repository="https://github.com/example/project", fetch_missing=True)
        self.assertEqual(code, 2)
        self.assertTrue(any("malformed or unverifiable upstream" in item for item in report["missing_license_texts"]))

    def test_partial_upstream_download_is_not_cached_as_complete(self):
        self.registry_without_bundled_license()
        tree = json.dumps({"tree": [{"type": "blob", "path": "LICENSE"}, {"type": "blob", "path": "NOTICE"}]}).encode()
        error = urllib.error.HTTPError("https://example.org/NOTICE", 404, "Not Found", None, None)
        with patch.object(collector, "request", side_effect=[tree, b"copied first license bytes", error]):
            code, report, project = self.run_collector(
                source="registry+https://github.com/rust-lang/crates.io-index",
                repository="https://github.com/example/project", fetch_missing=True)
        self.assertEqual(code, 2)
        self.assertEqual(len(report["dependencies"][0]["notices"]), 1)
        self.assertFalse((project / "third_party/cargo/fixture-1.0.0/upstream-sources.json").exists())
        self.assertTrue(any("HTTP 404" in item for item in report["missing_license_texts"]))


if __name__ == "__main__":
    unittest.main()
