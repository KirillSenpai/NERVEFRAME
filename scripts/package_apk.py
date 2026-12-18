"""Add ARM64 native libraries to a resource-linked native-only APK."""

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import zipfile


parser = argparse.ArgumentParser()
parser.add_argument("--base", type=Path, required=True)
parser.add_argument("--app-library", type=Path, required=True)
parser.add_argument("--app-library-name", default="libopenstreamxr_smoke.so")
parser.add_argument("--loader-library", type=Path, required=True)
parser.add_argument("--notices-root", type=Path, help="Prepared inventory root with THIRD_PARTY.md and third_party/dependencies.json")
parser.add_argument("--output", type=Path, required=True)
args = parser.parse_args()

if not re.fullmatch(r"lib[A-Za-z0-9_]+\.so", args.app_library_name) or args.app_library_name == "libopenxr_loader.so":
    parser.error("invalid application library basename")
libraries = {
    f"lib/arm64-v8a/{args.app_library_name}": args.app_library,
    "lib/arm64-v8a/libopenxr_loader.so": args.loader_library,
}
for name, source in libraries.items():
    data = source.read_bytes()
    if data[:5] != b"\x7fELF\x02" or int.from_bytes(data[18:20], "little") != 183:
        raise SystemExit(f"{name} is not a 64-bit ARM ELF library")

project = Path(__file__).resolve().parents[1]
inventory_root = args.notices_root or project
notices = inventory_root / "third_party"
if args.notices_root:
    # Package the current inventory, rather than all files left by previous
    # collections. Preserve the hierarchy used by its relative notice links.
    report_path = notices / "dependencies.json"
    report = json.loads(report_path.read_bytes())
    records = {}
    for package in report["dependencies"] + report.get("external_notice_requirements", []):
        for item in package["notices"] + (package.get("upstream_source_resolution") or {}).get("evidence", []):
            relative = item["path"]
            key = PurePosixPath(relative)
            if key.is_absolute() or ".." in key.parts or key.as_posix() != relative or "\\" in relative or ":" in relative:
                raise SystemExit(f"Unsafe notice path: {relative}")
            source = (inventory_root / relative).resolve()
            if not source.is_relative_to(notices.resolve()):
                raise SystemExit(f"Notice outside inventory: {relative}")
            if hashlib.sha256(source.read_bytes()).hexdigest() != item["sha256"]:
                raise SystemExit(f"Notice hash mismatch: {relative}")
            records[relative] = source
    notice_files = sorted({**records, "third_party/dependencies.json": report_path}.items())
    summary = inventory_root / "THIRD_PARTY.md"
    if not summary.is_file():
        raise SystemExit("Prepared inventory is missing THIRD_PARTY.md")
else:
    notice_files = [(source.relative_to(project).as_posix(), source)
                    for source in sorted(notices.rglob("*")) if source.is_file()]
    summary = project / "THIRD_PARTY.md"

args.output.parent.mkdir(parents=True, exist_ok=True)
with zipfile.ZipFile(args.base) as base, zipfile.ZipFile(args.output, "w") as output:
    for entry in base.infolist():
        output.writestr(entry, base.read(entry.filename))
    for name, source in libraries.items():
        entry = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
        entry.compress_type = zipfile.ZIP_STORED
        entry.external_attr = 0o100644 << 16
        output.writestr(entry, source.read_bytes())
    for relative, source in notice_files:
        output.write(source, "assets/licenses/" + relative, compress_type=zipfile.ZIP_DEFLATED)
    for source in (project / "LICENSE-MIT", project / "LICENSE-APACHE", summary):
        if source.exists():
            output.write(source, "assets/licenses/" + source.name, compress_type=zipfile.ZIP_DEFLATED)
print(f"Packaged {args.output}")
