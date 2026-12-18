#!/usr/bin/env python3
"""Collect unmodified dependency notices from Cargo sources and a loader AAR.

Reads package sources, archives and pinned official license texts. Does not
execute Cargo, Git, an installer, or APK.
Use --fetch-missing to retrieve notices omitted from crate archives, exclusively
from each package's official GitHub repository at its .cargo_vcs_info revision.
Git checkouts require HEAD to match the full commit in Cargo metadata. Explicit
MIT workspace inheritance can be checked with Python 3.11+; no license is guessed.
"""
# SPDX-License-Identifier: MIT OR Apache-2.0
from __future__ import annotations

import argparse
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import tarfile
import urllib.parse
import urllib.request
import urllib.error
import zipfile

try:
    import tomllib  # Python 3.11+, needed for workspace inheritance and pinned registry declarations.
except ImportError:
    tomllib = None


NOTICE_NAME = re.compile(r"^(?:(?:mit|apache|bsd|isc|zlib|cc0|llvm)[._-])?(?:licen[cs]e|copying|copyright|notice|authors|unlicense)(?:[._-].*)?$", re.I)
LICENSE_TEXT_NAME = re.compile(r"^(?:(?:mit|apache|bsd|isc|zlib|cc0|llvm)[._-])?(?:licen[cs]e|copying|unlicense)(?:[._-].*)?$", re.I)
NOTICE_DIRS = {"licenses", "licences", "copyrights", "notices"}
GPL_FAMILY = re.compile(r"\b(?:AGPL|LGPL|GPL)(?:-|\b)", re.I)
COMMIT = re.compile(r"[a-fA-F0-9]{40}")
ALVR_REVISION = "a9f6542fa507a841f40ab4f3fcb531427cd02550"
SETTINGS_SCHEMA_REVISION = "676185f35869f05a90fcc81f66a4bbd9d86f9c12"
OBOE_WRAPPER_REVISION = "7ea2b9b3bc9cdfa9ed4cbfeafdcafb47b3fac4e7"
OBOE_VENDOR_REVISION = "86165b8249bc22b9ef70b69e20323244b6f08d88"
STANDARD_ROOT = Path(__file__).resolve().parents[1] / "third_party" / "standard-licenses"
STANDARD_PROVENANCE_SHA256 = "c3689fde6daa4b139d5a3f74be96c1e9bb0a8d840d9e6f287b5f96ad858b98ad"
STANDARD_TARGETS = {("hexf-parse", "0.2.1"), ("oboe", "0.6.1"), ("oboe-sys", "0.6.1")}
# Published wit-bindgen-rt 0.33.0 inherited the wrong repository URL. This
# exception is tied to the published VCS revision and exact primary manifests.
WIT_RT_REVISION = "66bfda38bee488df27692311e364d79a3cd301a7"
WIT_RT_PROOF = {
    "Cargo.toml": "23fd04ac704dfbc71ed61a880a575bdf356523397bb97b3296b14abff9e6e352",
    "crates/guest-rust/rt/Cargo.toml": "c7fb77af1b61115a2b1dbe81e09799f9c6cf270710b12ab826d7266aebd841b1",
}

# Compare the complete standard grant/disclaimer, not just an MIT-looking title
# or a package's SPDX declaration. Copyright lines remain in the copied file.
MIT_BODY = '''Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:
The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.
THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.'''


def is_mit_notice(data: bytes) -> bool:
    normalized = " ".join(data.decode("utf-8-sig", errors="replace").split())
    return " ".join(MIT_BODY.split()) in normalized


def git_checkout(root: Path) -> tuple[Path | None, str | None]:
    """Read HEAD without running Git or trusting Cargo's checkout folder name."""
    for candidate in (root, *root.parents):
        marker = candidate / ".git"
        if marker.is_dir():
            git_dir = marker
        elif marker.is_file():
            line = marker.read_text(encoding="utf-8").strip()
            if not line.startswith("gitdir: "):
                return candidate, None
            git_dir = (candidate / line[8:]).resolve()
        else:
            continue
        head_file = git_dir / "HEAD"
        if not head_file.is_file():
            return candidate, None
        head = head_file.read_text(encoding="ascii").strip()
        if COMMIT.fullmatch(head):
            return candidate, head.lower()
        if not head.startswith("ref: "):
            return candidate, None
        ref = head[5:]
        if not re.fullmatch(r"refs/[A-Za-z0-9_./-]+", ref) or ".." in ref.split("/"):
            return candidate, None
        common = git_dir
        if (git_dir / "commondir").is_file():
            common = (git_dir / (git_dir / "commondir").read_text(encoding="utf-8").strip()).resolve()
        for directory in dict.fromkeys([git_dir, common]):
            ref_file = directory / ref
            if ref_file.is_file():
                value = ref_file.read_text(encoding="ascii").strip()
                return candidate, value.lower() if COMMIT.fullmatch(value) else None
            packed = directory / "packed-refs"
            if packed.is_file():
                for line in packed.read_text(encoding="ascii").splitlines():
                    fields = line.split()
                    if len(fields) == 2 and fields[1] == ref and COMMIT.fullmatch(fields[0]):
                        return candidate, fields[0].lower()
        return candidate, None
    return None, None


def public_git_source(source: str) -> tuple[str | None, str | None]:
    parsed = urllib.parse.urlsplit(source.removeprefix("git+"))
    revision = parsed.fragment.lower() if COMMIT.fullmatch(parsed.fragment) else None
    # Do not export credentials, local checkout URLs or local machine paths.
    if parsed.scheme not in ("https", "http", "ssh") or not parsed.hostname:
        return None, revision
    authority = parsed.hostname
    if parsed.port:
        authority += f":{parsed.port}"
    return urllib.parse.urlunsplit((parsed.scheme, authority, parsed.path, "", "")), revision


def source_context(package: dict, source_root: Path) -> dict:
    source = package.get("source")
    if source and source.startswith("registry+"):
        return {"kind": "registry", "origin": "published crate archive", "issues": []}
    try:
        checkout, head = git_checkout(source_root)
    except (OSError, UnicodeError):
        checkout, head = None, None
    context = {"kind": "path" if source is None else "unknown", "checkout": checkout,
               "head": head, "revision": head, "origin": "local path dependency", "issues": []}
    if source and source.startswith("git+"):
        repository, revision = public_git_source(source)
        context.update(kind="git", repository=repository, revision=revision,
                       origin="Git checkout at Cargo source revision", verified=bool(revision and head == revision))
        if not context["verified"]:
            context["origin"] = "unverified Git checkout"
            context["issues"].append("Git HEAD does not match a full commit in Cargo metadata source")
        if repository is None:
            context["issues"].append("Git source has no exportable remote URL; local paths/credentials omitted")
    elif source is not None:
        context["issues"].append("unsupported Cargo source kind")
        context["origin"] = "unverified Cargo source"
    return context


def inherited_mit_notices(package: dict, source_root: Path, context: dict) -> tuple[list[Path], dict | None]:
    """Only accept an explicit, independently checkable MIT inheritance chain."""
    if tomllib is None or package.get("license") != "MIT":
        return [], None
    if context["kind"] == "git" and not context.get("verified"):
        return [], None
    manifest = source_root / "Cargo.toml"
    document = tomllib.loads(manifest.read_text(encoding="utf-8"))
    declaration = document.get("package", {})
    inherited = declaration.get("license") == {"workspace": True}
    direct_pinned = (context["kind"] == "git" and context.get("verified")
        and context.get("repository") == "https://github.com/alvr-org/settings-schema-rs"
        and context.get("revision") == SETTINGS_SCHEMA_REVISION
        and package.get("name") in ("settings-schema", "settings-schema-derive")
        and declaration.get("name") == package.get("name") and declaration.get("license") == "MIT")
    if not inherited and not direct_pinned:
        return [], None
    explicit_workspace = declaration.get("workspace")
    candidates = [(source_root / explicit_workspace).resolve()] if explicit_workspace else [source_root, *source_root.parents]
    for workspace in candidates:
        workspace_manifest = workspace / "Cargo.toml"
        if not workspace_manifest.is_file() or not source_root.is_relative_to(workspace):
            continue
        root_document = tomllib.loads(workspace_manifest.read_text(encoding="utf-8"))
        settings = root_document.get("workspace")
        if not isinstance(settings, dict):
            continue
        workspace_license = settings.get("package", {}).get("license")
        if (inherited and workspace_license != "MIT") or (direct_pinned and workspace_license not in (None, "MIT")):
            return [], None
        relative = source_root.relative_to(workspace).as_posix()
        members = settings.get("members", [])
        excludes = settings.get("exclude", [])
        if relative != "." and (not any(PurePosixPath(relative).match(pattern) for pattern in members)
                                or any(PurePosixPath(relative).match(pattern) for pattern in excludes)):
            return [], None
        checkout = context.get("checkout")
        if context["kind"] == "git" and (checkout is None or not workspace.is_relative_to(checkout)):
            return [], None
        notices = [path for path in workspace.iterdir() if path.is_file()
                   and NOTICE_NAME.fullmatch(path.name) and is_mit_notice(path.read_bytes())]
        if not notices:
            return [], None
        return sorted(notices), {
            "declaration": "package.license.workspace = true" if inherited else "package.license = MIT; package belongs to the verified pinned root workspace",
            "declaration_mode": "workspace-inherited" if inherited else "direct-package-with-root-workspace-notice",
            "workspace_license": workspace_license,
            "root_notice_license": "MIT",
            "package_manifest_sha256": sha256(manifest.read_bytes()),
            "workspace_manifest_sha256": sha256(workspace_manifest.read_bytes()),
            "package_path_in_workspace": relative,
            "root_notice_validation": "complete standard MIT grant and disclaimer present; text copied verbatim",
        }
    return [], None


def confined_file(base: Path, relative: str) -> Path:
    if not isinstance(relative, str) or "\\" in relative or ":" in relative:
        raise ValueError("non-portable external notice path")
    path = PurePosixPath(relative)
    if path.is_absolute() or ".." in path.parts or not path.parts:
        raise ValueError("external notice path escapes its root")
    resolved = base.joinpath(*path.parts).resolve()
    if not resolved.is_relative_to(base.resolve()) or not resolved.is_file():
        raise ValueError("external notice input is absent or outside its root")
    return resolved


def standard_notice_bundle(package: dict, root: Path, output: Path, project: Path) -> tuple[list[dict], dict]:
    """Verify an exact crates.io archive before supplying an official standard text.

    The reviewed archives and their pinned repository roots have no standalone
    package license file. The vendored C++ Oboe notices remain independent.
    """
    name, version = package["name"], package["version"]
    if tomllib is None or (name, version) not in STANDARD_TARGETS:
        raise ValueError("unapproved package or TOML reader unavailable")
    key = f"{name}-{version}"
    raw = confined_file(STANDARD_ROOT, "provenance.json").read_bytes()
    if sha256(raw) != STANDARD_PROVENANCE_SHA256:
        raise ValueError("standard license provenance mismatch")
    index = json.loads(raw)
    pin = index["packages"][key]
    if (package["source"] != index["source"] or package.get("license_file")
            or any(package.get(k) != pin[k] for k in ("name", "version", "license", "repository"))
            or package.get("checksum") not in (None, pin["archive_sha256"])):
        raise ValueError("package identity or declaration mismatch")
    # Cargo installs registry/src/<index>/<crate>-<version> and keeps the
    # original bytes in registry/cache/<index>. Never extract archive paths.
    if root.name != key or root.parent.parent.name != "src":
        raise ValueError("unidentified Cargo cache")
    cache = root.parent.parent.parent / "cache" / root.parent.name
    data = confined_file(cache, f"{key}.crate").read_bytes()
    if sha256(data) != pin["archive_sha256"]:
        raise ValueError("archive checksum mismatch")
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for item in ("Cargo.toml", ".cargo_vcs_info.json"):
            member = archive.getmember(f"{key}/{item}")
            if not member.isfile() or archive.extractfile(member).read() != confined_file(root, item).read_bytes():
                raise ValueError("local metadata differs from archive")
        manifest = archive.extractfile(f"{key}/Cargo.toml").read()
        vcs = json.loads(archive.extractfile(f"{key}/.cargo_vcs_info.json").read())
    declared = tomllib.loads(manifest.decode("utf-8"))["package"]
    if (sha256(manifest) != pin["manifest_sha256"] or vcs["git"]["sha1"] != pin["revision"]
            or vcs.get("path_in_vcs") != pin["path_in_vcs"]
            or any(declared.get(k) != package.get(k) for k in ("name", "version", "license", "repository", "authors"))
            or [a.split("<")[0].strip() for a in declared["authors"]] != pin["credited_authors"]):
        raise ValueError("manifest or VCS evidence mismatch")
    spdx = pin["license"]
    source = index["texts"][spdx]
    body = confined_file(STANDARD_ROOT, f"{spdx}.txt").read_bytes()
    if sha256(body) != source["sha256"]:
        raise ValueError("license text checksum mismatch")
    credits = (f"{name} {version}\nPackage authors: {', '.join(pin['credited_authors'])}\n"
               f"Repository: {pin['repository']}\nRevision: {pin['revision']}\n"
               f"Declared license: {spdx}\nOfficial text: {source['source_url']}\n"
               "NERVEFRAME supplied this standard text separately. The crate and "
               "pinned repository root omit a standalone package license file.\n").encode()
    notices = []
    directory = output / "standard"
    directory.mkdir(parents=True, exist_ok=True)
    for filename, payload, origin, url in (
        (f"{spdx}.txt", body, "official standard license text", source["source_url"]),
        ("CREDITS.txt", credits, "NERVEFRAME credits from pinned Cargo manifest", pin["repository"]),
    ):
        dest = directory / filename
        dest.write_bytes(payload)
        notices.append({"path": dest.relative_to(project).as_posix(), "sha256": sha256(payload),
                        "origin": origin, "source_url": url})
    return notices, {**pin, "standard_text": source, "provenance_sha256": sha256(raw),
                     "package_license_file_found": False, "retrieved_on": index["retrieved_on"]}


def external_notice_bundle(identifier: str, context: dict, manifest_path: Path | None,
                           output: Path, project: Path) -> dict:
    """Validate explicit prepared evidence; do not infer a font or binary license."""
    if manifest_path is None:
        return {"status": "unresolved: no external notice manifest supplied", "notices": []}
    try:
        manifest_bytes = manifest_path.read_bytes()
        manifest = json.loads(manifest_bytes.decode("utf-8-sig"))
        if manifest.get("schema_version") != 1 or not context.get("verified"):
            raise ValueError("unverified external manifest/source")
        if manifest.get("source_revision") != context.get("revision"):
            raise ValueError("external manifest revision mismatch")
        repository = public_git_source("git+" + manifest.get("source_repository", ""))[0]
        if not repository or repository.removesuffix(".git") != context["repository"].removesuffix(".git"):
            raise ValueError("external manifest repository mismatch")
        entries = [entry for entry in manifest.get("entries", []) if entry.get("id") == identifier]
        if len(entries) != 1:
            raise ValueError("external notice entry missing or duplicated")
        entry = entries[0]
        expected_license = {"alvr-ubuntu-font": "Ubuntu Font Licence 1.0",
                            "openvr-build-inputs": "BSD-3-Clause (Valve)", "oboe-vendor": "Apache-2.0"}[identifier]
        if entry.get("source_revision") != context["revision"] or entry.get("license") != expected_license:
            raise ValueError("external entry revision/license mismatch")
        checkout = context.get("checkout")
        if checkout is None or not entry.get("assets") or not entry.get("notices"):
            raise ValueError("external manifest lacks assets or notices")
        if identifier == "oboe-vendor" and (
            entry.get("submodule_revision") != OBOE_VENDOR_REVISION
            or entry.get("submodule_repository") != "https://github.com/google/oboe"
            or entry.get("submodule_path") != "sys/oboe"
        ):
            raise ValueError("incorrect Oboe vendor identity")
        checked_assets = []
        for asset in entry["assets"]:
            path = confined_file(checkout, asset["path"])
            expected = [asset["sha256"], *asset.get("sha256_variants", [])]
            if not all(isinstance(value, str) and re.fullmatch(r"[a-f0-9]{64}", value) for value in expected):
                raise ValueError("external asset has invalid SHA-256")
            actual = sha256(path.read_bytes())
            if actual not in expected:
                raise ValueError("external source asset hash mismatch")
            checked_assets.append({"source_path": asset["path"], "sha256": actual})
        required_assets = {"alvr-ubuntu-font": {"alvr/graphics/resources/Ubuntu-Medium.ttf"},
                           "openvr-build-inputs": {"openvr/LICENSE", "openvr/headers/openvr_driver.h", "openvr/headers/openvr.h"},
                           "oboe-vendor": {"oboe/include/oboe/Oboe.h", "oboe/src/common/AudioStream.cpp"}}[identifier]
        if not required_assets.issubset({item["source_path"] for item in checked_assets}):
            raise ValueError("external manifest omits required source assets")
        if identifier == "oboe-vendor":
            vendor_files = {path.relative_to(checkout).as_posix()
                            for path in (checkout / "oboe").rglob("*") if path.is_file()}
            if vendor_files != {item["source_path"] for item in checked_assets}:
                raise ValueError("external manifest does not cover the complete vendored Oboe subtree")
        prepared = []
        for notice in entry["notices"]:
            path = confined_file(manifest_path.parent, notice["path"])
            data = path.read_bytes()
            if not re.fullmatch(r"[a-f0-9]{64}", notice["sha256"]) or sha256(data) != notice["sha256"]:
                raise ValueError("external notice hash mismatch")
            url = public_git_source("git+" + notice.get("source_url", ""))[0]
            if not url or not url.startswith("https://"):
                raise ValueError("external notice has no public HTTPS source")
            prepared.append((notice, data, url))
        required_notices = {"alvr-ubuntu-font": {"Ubuntu-Font-Licence-1.0.txt", "Ubuntu-Medium-attribution.txt"},
                            "openvr-build-inputs": {"OpenVR-LICENSE.txt"},
                            "oboe-vendor": {"Google-Oboe-LICENSE.txt"}}[identifier]
        if not required_notices.issubset({notice["path"] for notice, _, _ in prepared}):
            raise ValueError("external manifest omits required notice texts")
        notices = []
        for notice, data, url in prepared:
            target = output / "external" / identifier / notice["path"]
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            notices.append({"path": target.relative_to(project).as_posix(),
                            "origin": "verified external notice manifest", "source_url": url, "sha256": sha256(data)})
        return {"status": "resolved: notice and source asset hashes match supplied manifest",
                "manifest_sha256": sha256(manifest_bytes), "source_revision": context["revision"],
                "assets": checked_assets, "notices": notices}
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        # Keep local paths and exception payloads out of the exported report.
        return {"status": "unresolved: external manifest identity, file confinement, required entries or SHA-256 verification failed", "notices": []}


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def safe_component(value: str) -> str:
    if not re.fullmatch(r"[A-Za-z0-9_.+\-]+", value):
        raise ValueError(f"Unsafe package path component: {value!r}")
    return value


def json_write(path: Path, value: object) -> None:
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def request(url: str) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "OpenStreamXR-License-Collector/0.1"})
    for attempt in range(3):
        try:
            with urllib.request.urlopen(req, timeout=15) as response:
                return response.read()
        except urllib.error.HTTPError:
            raise
        except (urllib.error.URLError, TimeoutError):
            if attempt == 2:
                raise
    raise AssertionError("unreachable")


def canonical_github_repository(repository: str) -> tuple[str, bool]:
    parsed = urllib.parse.urlsplit(repository)
    parts = parsed.path.strip("/").split("/")
    if parsed.scheme not in ("http", "https") or parsed.hostname != "github.com" or parsed.username or parsed.password:
        return repository, False
    if len(parts) < 2 or not all(re.fullmatch(r"[A-Za-z0-9_.-]+", value) for value in parts[:2]):
        return repository, False
    tree_url = len(parts) >= 4 and parts[2] == "tree"
    if len(parts) != 2 and not tree_url:
        return repository, False
    repo = parts[1].removesuffix(".git")
    return f"https://github.com/{parts[0]}/{repo}", tree_url


def upstream_notice_paths(repo: str, revision: str) -> list[str]:
    tree = json.loads(request(f"https://api.github.com/repos/{repo}/git/trees/{revision}"))
    if not isinstance(tree, dict) or not isinstance(tree.get("tree"), list):
        raise ValueError("malformed upstream Git tree")
    if tree.get("truncated"):
        raise ValueError("upstream Git tree is truncated")
    paths = [node["path"] for node in tree["tree"] if node["type"] == "blob" and NOTICE_NAME.fullmatch(node["path"])]
    for node in tree["tree"]:
        if node["type"] != "tree" or node["path"].lower() not in NOTICE_DIRS:
            continue
        nested = json.loads(request(f"https://api.github.com/repos/{repo}/git/trees/{node['sha']}?recursive=1"))
        if not isinstance(nested, dict) or not isinstance(nested.get("tree"), list):
            raise ValueError("malformed upstream notice directory")
        if nested.get("truncated"):
            raise ValueError("upstream notice directory is truncated")
        paths.extend(node["path"] + "/" + child["path"] for child in nested["tree"] if child["type"] == "blob")
    return sorted(paths)


def verified_registry_repository(package: dict, source_root: Path, vcs: dict,
                                 package_output: Path, project: Path, fetch_missing: bool) -> tuple[str, dict | None]:
    declared = package.get("repository") or ""
    if (package["name"], package["version"], vcs.get("git", {}).get("sha1"), declared) != (
            "wit-bindgen-rt", "0.33.0", WIT_RT_REVISION, "https://github.com/bytecodealliance/wasi-rs"):
        canonical, tree_url = canonical_github_repository(declared)
        if canonical == declared:
            return declared, None
        proof = {"declared_repository": declared, "resolved_repository": canonical,
                 "revision": vcs.get("git", {}).get("sha1"),
                 "reason": "Same GitHub repository; HTTP upgraded to HTTPS and optional .git suffix removed", "evidence": []}
        if tree_url:
            revision = vcs.get("git", {}).get("sha1", "")
            path_in_vcs = vcs.get("path_in_vcs")
            if not COMMIT.fullmatch(revision) or not isinstance(path_in_vcs, str):
                raise ValueError("tree URL canonicalization lacks exact VCS revision/path proof")
            path = PurePosixPath(path_in_vcs) / "Cargo.toml"
            if path.is_absolute() or ".." in path.parts or "\\" in path.as_posix():
                raise ValueError("unsafe VCS package manifest path")
            original = (source_root / "Cargo.toml.orig").read_bytes()
            target = package_output / "upstream-evidence" / "package-Cargo.toml"
            url = "https://raw.githubusercontent.com/" + canonical.removeprefix("https://github.com/") + f"/{revision}/" + path.as_posix()
            data = target.read_bytes() if target.is_file() else b""
            # Some crate archives preserve a publisher's Windows checkout
            # line endings. Retain both hashes and normalize only for proof.
            original_lf = original.replace(b"\r\n", b"\n")
            if data.replace(b"\r\n", b"\n") != original_lf:
                if not fetch_missing:
                    raise ValueError("tree URL proof absent; enable --fetch-missing")
                data = request(url)
                if data.replace(b"\r\n", b"\n") != original_lf:
                    raise ValueError("tree URL manifest differs from published Cargo.toml.orig")
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(data)
            proof["reason"] = "Pinned VCS package manifest matches published Cargo.toml.orig after only CRLF-to-LF normalization"
            proof["path_in_vcs"] = path_in_vcs
            proof["published_manifest_sha256"] = sha256(original)
            proof["evidence"] = [{"path": target.relative_to(project).as_posix(), "origin": url, "sha256": sha256(data)}]
        return canonical, proof
    package_path = "crates/guest-rust/rt/Cargo.toml"
    if vcs.get("path_in_vcs") != "crates/guest-rust/rt" or sha256((source_root / "Cargo.toml.orig").read_bytes()) != WIT_RT_PROOF[package_path]:
        raise ValueError("published wit-bindgen-rt manifest/VCS path does not match verified correction")
    resolved = "https://github.com/bytecodealliance/wit-bindgen"
    evidence = []
    documents = {}
    for source_path, expected_hash in WIT_RT_PROOF.items():
        filename = "workspace-Cargo.toml" if source_path == "Cargo.toml" else "package-Cargo.toml"
        target = package_output / "upstream-evidence" / filename
        url = f"https://raw.githubusercontent.com/bytecodealliance/wit-bindgen/{WIT_RT_REVISION}/{source_path}"
        data = target.read_bytes() if target.is_file() else b""
        if sha256(data) != expected_hash:
            if not fetch_missing:
                raise ValueError("verified repository correction evidence absent; enable --fetch-missing")
            data = request(url)
            if sha256(data) != expected_hash:
                raise ValueError("upstream correction evidence hash mismatch")
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
        documents[source_path] = data
        evidence.append({"path": target.relative_to(project).as_posix(), "origin": url, "sha256": expected_hash})
    if documents[package_path] != (source_root / "Cargo.toml.orig").read_bytes():
        raise ValueError("upstream package manifest differs from published original")
    if tomllib is not None:
        workspace_package = tomllib.loads(documents["Cargo.toml"].decode("utf-8"))["workspace"]["package"]
        if workspace_package["version"] != package["version"] or workspace_package["license"] != package.get("license"):
            raise ValueError("upstream workspace version/license differs from published metadata")
    return resolved, {"declared_repository": declared, "resolved_repository": resolved,
        "revision": WIT_RT_REVISION, "path_in_vcs": vcs["path_in_vcs"],
        "reason": "Pinned upstream package manifest is byte-identical to published Cargo.toml.orig; pinned workspace version/license match. The published inherited repository URL is retained as declared metadata.",
        "evidence": evidence}


def upstream_failure(name: str, version: str, repository: str, revision: str | None, error: Exception) -> str:
    if isinstance(error, urllib.error.HTTPError):
        detail = f"HTTP {error.code}"
        error.close()
    elif isinstance(error, (urllib.error.URLError, TimeoutError)):
        detail = "network error/timeout"
    else:
        detail = "malformed or unverifiable upstream response/evidence"
    return f"{name} {version}: upstream notice lookup failed: {detail}; repository={repository}; revision={revision or 'not recorded'}"


def notice_files(root: Path) -> list[Path]:
    result = []
    for path in root.rglob("*"):
        if not path.is_file():
            continue
        relative = path.relative_to(root)
        if NOTICE_NAME.fullmatch(path.name) or any(part.lower() in NOTICE_DIRS for part in relative.parts[:-1]):
            result.append(path)
    return sorted(result)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--metadata", type=Path, required=True, help="cargo metadata --format-version 1 JSON")
    parser.add_argument("--loader-aar", type=Path, required=True)
    parser.add_argument("--loader-version", default="1.1.65")
    parser.add_argument("--project-root", type=Path, default=Path(__file__).resolve().parents[1],
                        help="Output root for third_party/ and THIRD_PARTY.md; use a separate directory for standalone adapters")
    parser.add_argument("--fetch-missing", action="store_true")
    parser.add_argument("--scope", choices=("all", "android-arm64"), default="all",
                        help="Use android-arm64 with cargo metadata --filter-platform aarch64-linux-android")
    parser.add_argument("--oboe-notice-manifest", type=Path,
                        help="Verified Google Oboe submodule notices and source hashes for oboe-sys 0.6.1")
    parser.add_argument("--external-notice-manifest", type=Path,
                        help="Prepared ALVR font/OpenVR notice manifest with source revision and exact asset/notice hashes")
    args = parser.parse_args()
    project = args.project_root.resolve()
    output = project / "third_party"
    output.mkdir(parents=True, exist_ok=True)
    metadata_bytes = args.metadata.read_bytes()
    metadata = json.loads(metadata_bytes.decode("utf-8-sig"))
    workspace_members = set(metadata.get("workspace_members", []))
    dependencies = []
    missing = []
    external_requirements = []
    fetched_trees: dict[tuple[str, str], list[str]] = {}

    for package in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
        if package["id"] in workspace_members:
            continue
        name, version = package["name"], package["version"]
        source_root = Path(package["manifest_path"]).parent.resolve()
        context = source_context(package, source_root)
        folder = f"{safe_component(name)}-{safe_component(version)}"
        if context["kind"] == "git":
            folder += "-git-" + (context.get("revision") or context.get("head") or "unverified")[:12]
        elif context["kind"] != "registry":
            folder += "-path-" + sha256((source_root / "Cargo.toml").read_bytes())[:12]
        package_output = output / "cargo" / folder
        package_output.mkdir(parents=True, exist_ok=True)
        missing.extend(f"{name} {version}: {issue}" for issue in context["issues"])
        notices = []
        sources = notice_files(source_root)
        explicit_license = package.get("license_file")
        if explicit_license:
            explicit = (source_root / explicit_license).resolve()
            if not explicit.is_relative_to(source_root.resolve()):
                if context["kind"] == "registry":
                    raise ValueError(f"{name}: license_file is outside package root")
                missing.append(f"{name} {version}: license_file outside package root needs explicit review; not copied")
            elif explicit.is_file() and explicit not in sources:
                sources.append(explicit)
        # jpeg-encoder's extra IJG terms are embedded in the DCT source rather
        # than a LICENSE-named file, so filename-only collection is incomplete.
        if name == "jpeg-encoder" and "IJG" in (package.get("license") or ""):
            readme = source_root / "README.md"
            if readme.is_file() and readme not in sources:
                sources.append(readme)
            dct_source = source_root / "src" / "fdct.rs"
            dct_bytes = dct_source.read_bytes()
            header = re.match(rb"/\*.*?\*/(?:\r?\n)?", dct_bytes, re.S)
            if not header or b"Independent JPEG Group" not in header[0]:
                raise ValueError(f"{name} {version}: expected embedded IJG notice was not found")
            target = package_output / "embedded" / "IJG-fdct-header.txt"
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(header[0])
            notices.append({
                "path": target.relative_to(project).as_posix(),
                "origin": context["origin"] + ", verbatim embedded source header",
                "source_path": "src/fdct.rs",
                "source_sha256": sha256(dct_bytes),
                "extraction": "first complete C-style comment, bytes unchanged",
                "sha256": sha256(header[0]),
            })
        for source in sources:
            if not source.resolve().is_relative_to(source_root):
                missing.append(f"{name} {version}: notice symlink escapes package root; not copied")
                continue
            relative = source.relative_to(source_root)
            target = package_output / "crate" / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
            notices.append({
                "path": target.relative_to(project).as_posix(),
                "origin": context["origin"],
                "source_path": relative.as_posix(),
                "sha256": sha256(target.read_bytes()),
            })

        vcs_file = source_root / ".cargo_vcs_info.json"
        vcs = json.loads(vcs_file.read_text(encoding="utf-8")) if vcs_file.is_file() else {}
        revision = vcs.get("git", {}).get("sha1") if context["kind"] == "registry" else context.get("revision")
        top_level_notices = any(len(path.relative_to(source_root).parts) == 1 for path in sources)
        inheritance = None
        upstream_resolution = None
        standard = None
        if context["kind"] != "registry":
            try:
                inherited, inheritance = inherited_mit_notices(package, source_root, context)
            except (OSError, ValueError, TypeError):
                inherited, inheritance = [], None
                missing.append(f"{name} {version}: cannot verify workspace license inheritance")
            for source in inherited:
                target = package_output / "workspace" / source.name
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(source, target)
                notices.append({"path": target.relative_to(project).as_posix(),
                    "origin": context["origin"] + (", explicitly inherited workspace MIT notice" if inheritance["declaration_mode"] == "workspace-inherited"
                                                   else ", direct package MIT declaration with pinned root workspace notice"),
                    "source_path": source.name, "sha256": sha256(target.read_bytes())})
            package_licenses = [source for source in sources if len(source.relative_to(source_root).parts) == 1
                                and LICENSE_TEXT_NAME.fullmatch(source.name)
                                and source.resolve().is_relative_to(source_root)]
            if package.get("license") == "MIT":
                covered = any(is_mit_notice(source.read_bytes()) for source in package_licenses) or bool(inherited)
            else:
                covered = bool(package_licenses)
            if not covered:
                missing.append(f"{name} {version}: no proven package license text or explicit workspace MIT inheritance")
        elif (name, version) in STANDARD_TARGETS:
            try:
                extra, standard = standard_notice_bundle(package, source_root, package_output, project)
                notices.extend(extra)
            except (OSError, ValueError, KeyError, TypeError, tarfile.TarError, AttributeError) as error:
                # Avoid including cache paths or exception payloads in distributed metadata.
                missing.append(f"{name} {version}: standard license verification failed "
                               f"({type(error).__name__}). Check .crate, declared license, pins and official text")
        elif not top_level_notices:
            cache_index = package_output / "upstream-sources.json"
            try:
                cached = json.loads(cache_index.read_text(encoding="utf-8")) if cache_index.is_file() else []
                if not isinstance(cached, list):
                    cached = []
            except (OSError, ValueError):
                cached = []
            repository = package.get("repository") or ""
            try:
                repository, upstream_resolution = verified_registry_repository(
                    package, source_root, vcs, package_output, project, args.fetch_missing)
            except (urllib.error.URLError, TimeoutError, OSError, ValueError, KeyError, TypeError) as error:
                missing.append(upstream_failure(name, version, repository, revision, error))
                repository = ""  # Do not fetch licenses from an unproved correction.
            match = re.fullmatch(r"https://github\.com/([^/]+)/([^/]+?)(?:\.git)?/?", repository)
            if match and revision and re.fullmatch(r"[a-fA-F0-9]{40}", revision):
                repo = "/".join(match.groups())
                url_prefix = f"https://raw.githubusercontent.com/{repo}/{revision}/"
                valid_cached = [n for n in cached if isinstance(n, dict)
                                and isinstance(n.get("path"), str) and isinstance(n.get("sha256"), str)
                                and isinstance(n.get("origin"), str)
                                and n.get("origin", "").startswith(url_prefix)
                                and (project / n["path"]).is_file()
                                and sha256((project / n["path"]).read_bytes()) == n["sha256"]]
                if valid_cached and len(valid_cached) == len(cached):
                    notices.extend(valid_cached)
                elif args.fetch_missing:
                    key = (repo, revision)
                    upstream = []
                    complete = True
                    try:
                        if key not in fetched_trees:
                            fetched_trees[key] = upstream_notice_paths(repo, revision)
                        for filename in fetched_trees[key]:
                            # The Git tree is not trusted as a filesystem path.
                            notice_path = PurePosixPath(filename)
                            if notice_path.is_absolute() or ".." in notice_path.parts or "\\" in filename or ":" in filename:
                                raise ValueError("Unsafe upstream notice path")
                            url = url_prefix + urllib.parse.quote(filename)
                            data = request(url)
                            target = package_output / "upstream" / filename
                            target.parent.mkdir(parents=True, exist_ok=True)
                            target.write_bytes(data)
                            upstream.append({"path": target.relative_to(project).as_posix(),
                                             "origin": url, "sha256": sha256(data)})
                    except (urllib.error.URLError, TimeoutError, OSError, ValueError, KeyError, TypeError) as error:
                        complete = False
                        missing.append(upstream_failure(name, version, repository, revision, error))
                    if upstream and complete:
                        json_write(cache_index, upstream)
                    notices.extend(upstream)
            if not any(n["origin"].startswith("https://") for n in notices):
                missing.append(f"{name} {version}: no package/root upstream license text collected")

        dependency = {
            "name": name,
            "version": version,
            "license": package.get("license"),
            "repository": package.get("repository"),
            "authors": package.get("authors", []),
            "source": "Cargo dependency graph" if context["kind"] == "registry" else context["origin"],
            "source_revision": revision,
            "notices": notices,
        }
        if context["kind"] == "registry":
            dependency["crate_url"] = f"https://crates.io/crates/{name}/{version}"
            if standard:
                dependency["standard_license_provenance"] = standard
            if upstream_resolution:
                dependency["upstream_source_resolution"] = upstream_resolution
            if args.scope == "android-arm64" and name == "oboe-sys":
                repository = "https://github.com/katyo/oboe-rs"
                verified = (version == "0.6.1" and revision == OBOE_WRAPPER_REVISION
                            and package.get("license") == "Apache-2.0"
                            and package.get("repository") == repository and vcs.get("path_in_vcs") == "sys")
                bundle = external_notice_bundle("oboe-vendor", {
                    "verified": verified, "revision": revision, "repository": repository, "checkout": source_root,
                }, args.oboe_notice_manifest, output, project)
                external_requirements.append({"package": name, "source_path": "oboe/ (vendored Google Oboe C++)",
                    "declared_asset_license": "Apache-2.0", "vendor_revision": OBOE_VENDOR_REVISION,
                    "evidence": "The published 0.6.1 vendor files match the Git submodule pinned by its oboe-rs VCS revision; wrapper notices are tracked separately",
                    **bundle})
                dependency["notices"].extend(bundle["notices"])
                if not bundle["status"].startswith("resolved:"):
                    missing.append(f"{name} {version}: vendored Google Oboe requires a verified upstream notice")
        else:
            declared_repository = package.get("repository")
            dependency["repository"] = context.get("repository") or (
                public_git_source("git+" + declared_repository)[0] if declared_repository else None)
            dependency["notice_directory"] = package_output.relative_to(project).as_posix()
            dependency["source_provenance"] = {
                "kind": context["kind"], "repository_url": context.get("repository"),
                "cargo_source_revision": context.get("revision") if context["kind"] == "git" else None,
                "checkout_head": context.get("head"),
                "head_matches_cargo_source": context.get("verified") if context["kind"] == "git" else None,
                "package_path_in_checkout": source_root.relative_to(context["checkout"]).as_posix() if context.get("checkout") else None,
                "package_manifest_sha256": sha256((source_root / "Cargo.toml").read_bytes()),
                "workspace_license_inheritance": inheritance if inheritance is None or inheritance["declaration_mode"] == "workspace-inherited" else None,
                "verification_scope": "HEAD identity and listed notice hashes only; uncommitted source changes and complete source-tree integrity are not audited",
            }
            if inheritance is not None and inheritance["declaration_mode"] != "workspace-inherited":
                dependency["source_provenance"]["root_workspace_license_proof"] = inheritance
            known_alvr = context.get("revision") == ALVR_REVISION and context.get("verified")
            if known_alvr and name == "alvr_graphics" and (source_root / "resources" / "Ubuntu-Medium.ttf").is_file():
                bundle = external_notice_bundle("alvr-ubuntu-font", context, args.external_notice_manifest, output, project)
                external_requirements.append({"package": name, "source_path": "resources/Ubuntu-Medium.ttf",
                    "declared_asset_license": "Ubuntu Font Licence 1.0",
                    "evidence": "ALVR 20.14.1 embeds this font in src/lobby.rs; font name table declares Canonical copyright and Ubuntu Font Licence 1.0",
                    **bundle})
                dependency["notices"].extend(bundle["notices"])
                if not bundle["status"].startswith("resolved:"):
                    missing.append(f"{name} {version}: bundled Ubuntu-Medium.ttf requires verified external Ubuntu Font Licence 1.0 and attribution notices")
            if (args.scope == "all" and known_alvr
                    and not any(item.get("declared_asset_license") == "BSD-3-Clause (Valve)" for item in external_requirements)):
                bundle = external_notice_bundle("openvr-build-inputs", context, args.external_notice_manifest, output, project)
                external_requirements.append({"package": "alvr_server_openvr (Windows inputs)", "source_path": "openvr submodule: headers and Windows openvr_api library",
                    "declared_asset_license": "BSD-3-Clause (Valve)",
                    "evidence": "ALVR 20.14.1 server_openvr/build.rs uses openvr headers and links the Windows OpenVR library; this is Windows server scope, may be outside this Cargo graph, and Android inclusion is not established. Prepared header/license notices do not audit the full linked library distribution",
                    **bundle})
        dependencies.append(dependency)

    loader_folder = output / f"openxr-loader-{safe_component(args.loader_version)}"
    loader_folder.mkdir(parents=True, exist_ok=True)
    aar_bytes = args.loader_aar.read_bytes()
    with zipfile.ZipFile(args.loader_aar) as archive:
        names = [name for name in archive.namelist() if not name.endswith("/")
                 and NOTICE_NAME.fullmatch(PurePosixPath(name).name)]
        loader_notices = []
        for name in sorted(names):
            relative = PurePosixPath(name)
            if relative.is_absolute() or ".." in relative.parts:
                raise ValueError("Unsafe AAR notice entry")
            data = archive.read(name)
            target = loader_folder.joinpath(*relative.parts)
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            loader_notices.append({"path": target.relative_to(project).as_posix(),
                                   "origin": f"AAR:{name}", "sha256": sha256(data)})
    dependencies.append({
        "name": "openxr_loader_for_android",
        "version": args.loader_version,
        "license": "Apache-2.0",
        "repository": "https://github.com/KhronosGroup/OpenXR-SDK-Source",
        "source": "separately packaged Android OpenXR loader AAR",
        "artifact": f"org.khronos.openxr:openxr_loader_for_android:{args.loader_version}",
        "aar_sha256": sha256(aar_bytes),
        "notices": loader_notices,
    })
    gpl = [f"{p['name']} {p['version']}" for p in dependencies if GPL_FAMILY.search(p.get("license") or "")]
    cargo_scope = ("Non-workspace packages in Cargo metadata filtered for aarch64-linux-android, including build dependencies and proc macros"
                   if args.scope == "android-arm64" else
                   "All non-workspace packages in supplied Cargo metadata, including build/proc-macro and target-specific dependencies")
    report = {
        "schema_version": 1,
        "scope": cargo_scope + "; not a claim that every crate is linked into the APK. Separately packaged OpenXR loader AAR is included. External FFmpeg is documented separately in third_party/ffmpeg/provenance.json and docs/MEDIA_TOOLCHAIN.md, outside this Cargo inventory. OS libraries and development toolchains are excluded.",
        "cargo_package_count": len(dependencies) - 1,
        "cargo_metadata_sha256": sha256(metadata_bytes),
        "inventory_contains_local_paths": False,
        "gpl_family_in_declared_license_expressions": gpl,
        "missing_license_texts": missing,
        "external_notice_requirements": external_requirements,
        "dependencies": dependencies,
    }
    json_write(output / "dependencies.json", report)
    rows = ["# Third-party notices", "",
        f"This inventory contains **{len(dependencies) - 1} Cargo dependency packages** and the separately packaged **OpenXR Android loader {args.loader_version}**.", "",
        cargo_scope + ". A listed package is not necessarily linked into the Android APK. Android system libraries, Rust/Android/JDK build toolchains, and their distributions are outside this application dependency inventory.", "",
        "License expressions below reproduce package declarations. Text files are preserved byte-for-byte from published crate archives, verified Git checkouts, local path dependencies, exact upstream Git revisions when an archive omitted root licenses, or the loader AAR. Git/path sources are identified separately and never labeled as published crate archives. Explicit workspace MIT inheritance is recorded with manifest hashes. Source URLs and SHA-256 checksums are recorded in [third_party/dependencies.json](third_party/dependencies.json). Copyright/NOTICE/AUTHORS files found alongside license texts are also retained. Alternative license expressions are reproduced without choosing a license on the user's behalf.", "",
        "No GPL, LGPL, or AGPL identifiers were found in these declared package license expressions." if not gpl else "Declared license expressions containing a GPL-family identifier: " + ", ".join(gpl) + ". An OR expression may also offer MIT or Apache-2.0 alternatives; this flag does not select a license or establish that a package is linked into either application.", "",
        "This records source metadata and bundled notices; it is not a legal opinion or a binary provenance audit.", "",
        "This software is based in part on the work of the Independent JPEG Group. The jpeg-encoder IJG terms and copyright notices are preserved verbatim in its embedded source-header notice; its `(MIT OR Apache-2.0) AND IJG` expression includes an additional IJG requirement." if any(p["name"] == "jpeg-encoder" and "IJG" in (p.get("license") or "") for p in dependencies) else "",
        "",
        "| Package | Version | Declared license | Repository / notices |",
        "| --- | --- | --- | --- |"]
    for package in dependencies:
        repository = package.get("repository")
        folder = (f"third_party/openxr-loader-{args.loader_version}"
                  if package["name"] == "openxr_loader_for_android"
                  else package.get("notice_directory", f"third_party/cargo/{package['name']}-{package['version']}"))
        links = f"[notices]({folder})"
        if repository:
            links = f"[repository]({repository}), " + links
        rows.append(f"| {package['name']} | {package['version']} | {package.get('license') or 'not declared'} | {links} |")
    supplied = [d for d in dependencies if d.get("standard_license_provenance")]
    if supplied:
        rows += ["", "## Official standard texts supplied by NERVEFRAME", "",
                 "These packages declare a license in Cargo.toml. Their archives and pinned repository roots "
                 "omit standalone license files. NERVEFRAME verified the published archive, manifest, "
                 "revision and official text against pinned hashes. Credits are from the crate manifests.", ""]
        for d in supplied:
            p = d["standard_license_provenance"]
            rows.append(f"- {d['name']} {d['version']} ({', '.join(p['credited_authors'])}) "
                        f"[{p['license']}]({p['standard_text']['source_url']})")
    rows += ["", "## External FFmpeg media toolchain", "",
        "The desktop host invokes a separate FFmpeg process from a pinned LGPL shared build. FFmpeg and its DLLs are outside the Cargo dependency graph above; its binaries are downloaded into the local development cache and are not included in this source repository or the Android APK.", "",
        "The verified build reports `LGPL-3.0-or-later`. Its exact source revision, build recipes, archive and binary hashes, and reported license are recorded in [third_party/ffmpeg/provenance.json](third_party/ffmpeg/provenance.json). Preserved upstream license texts are in [third_party/ffmpeg](third_party/ffmpeg). See [docs/MEDIA_TOOLCHAIN.md](docs/MEDIA_TOOLCHAIN.md) for the build configuration, source and notice requirements when redistributing the external media toolchain.", "",
        "Regenerate the Cargo and OpenXR inventory with Python 3.11+.", "", "```text",
        "python scripts/collect_licenses.py --metadata <cargo-metadata.json> --loader-aar <loader.aar> --loader-version " + args.loader_version + " --fetch-missing",
        "```", "", "The metadata file may contain local source paths because the collector needs to read the Cargo cache; generated inventory and notices do not include those paths. Omit `--fetch-missing` to reuse already collected, hash-checked upstream notices without network access."]
    if missing:
        rows += ["", "Missing texts:", ""] + [f"- {item}" for item in missing]
    if external_requirements:
        rows += ["", "## External asset and build-input requirements", ""] + [
            f"- {item['package']}: `{item['source_path']}` — {item['declared_asset_license']}. {item['status']}. {item['evidence']}."
            for item in external_requirements]
    (project / "THIRD_PARTY.md").write_text("\n".join(rows) + "\n", encoding="utf-8")
    print(json.dumps({"cargo_dependencies": len(dependencies) - 1,
                      "loader": args.loader_version, "missing": missing, "gpl_declarations": gpl}))
    if missing:
        raise SystemExit(2)


if __name__ == "__main__":
    main()
