"""Generate THIRD_PARTY_NOTICES.txt from `cargo metadata` for the dupelens-app dependency tree (Windows target)."""
import json, subprocess, sys, os

root = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")
cargo = os.path.expanduser(r"~\.cargo\bin\cargo.exe")
meta = json.loads(subprocess.check_output([cargo, "metadata", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc"], cwd=root))
pk = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
start = next(p["id"] for p in meta["packages"] if p["name"] == "dupelens-app")
seen, stack = set(), [start]
while stack:
    i = stack.pop()
    if i in seen:
        continue
    seen.add(i)
    for d in nodes[i]["deps"]:
        # normal (non-dev, non-build) dependencies only
        if any(k.get("kind") in (None, "normal") for k in d["dep_kinds"]):
            stack.append(d["pkg"])
rows = sorted({(pk[i]["name"], pk[i]["version"], pk[i].get("license") or "see crate", (pk[i].get("repository") or pk[i].get("homepage") or "")) for i in seen if pk[i]["name"] not in ("dupelens-app", "dupelens-core")})
out = []
out.append("DupeLens third-party notices\n")
out.append("DupeLens itself is proprietary software of automatebd.xyz (see LICENSE.txt). It is built with the open-source Rust crates listed below.\n")
out.append("User interface toolkit: Slint 1.18.1, used under the Slint Royalty-free Desktop, Mobile, and Web Applications License 2.0")
out.append("(the About page displays the required AboutSlint attribution). Slint is also available under GPL-3.0-only.\n")
out.append("Audio decoding uses the Symphonia crates (MPL-2.0), used unmodified; their source code is available at https://github.com/pdeljanov/Symphonia.\n")
out.append("Each crate is distributed under the license shown; full license texts ship with the crate sources (https://crates.io).\n")
out.append(f"{'crate':40} {'version':14} license")
out.append("-" * 110)
for n, v, l, r in rows:
    out.append(f"{n:40} {v:14} {l}")
out.append("")
out.append(f"{len(rows)} crates.")
dest = sys.argv[1] if len(sys.argv) > 1 else "THIRD_PARTY_NOTICES.txt"
open(dest, "w", encoding="utf-8").write("\n".join(out) + "\n")
print(f"wrote {dest} with {len(rows)} crates")
# flag unusual licenses for manual review
for n, v, l, r in rows:
    if not any(x in l for x in ("MIT", "Apache", "BSD", "ISC", "Zlib", "Unlicense", "MPL", "CC0", "Unicode", "0BSD", "BSL", "GPL")):
        print("REVIEW:", n, v, l)
