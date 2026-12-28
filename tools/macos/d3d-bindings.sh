#!/bin/bash
# Updates crates/silica-d3d/filter.txt: the D3D12, DXGI and Win32 items
# silica-gpu and silica-shader name, which silica-d3d's build.rs generates
# for macOS (the windows crate is empty off Windows). Run it when a build for
# x86_64-apple-darwin says an item of `windows::...` is missing.
#
#   tools/macos/d3d-bindings.sh
#
# It generates the whole of the namespaces once (windows-bindgen 0.64.0, as
# build.rs uses), adds every item the two crates name, the types the methods
# of the interfaces they name take, and drops names bindgen does not take
# (nested unions such as D3D12_RESOURCE_BARRIER_0, which come with their
# parents).
set -euo pipefail
cd "$(dirname "$0")/../.."
tool=target/d3d-bindgen
mkdir -p "$tool/src"
cp rust-toolchain.toml "$tool/"
cat > "$tool/Cargo.toml" <<'TOML'
[package]
name = "d3d-bindgen"
version = "0.1.0"
edition = "2021"
[dependencies]
windows-bindgen = "=0.64.0"
[workspace]
TOML
cat > "$tool/src/main.rs" <<'RS'
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let _ = windows_bindgen::bindgen(args);
}
RS
(cd "$tool" && cargo build --release --quiet)
gen="$tool/target/release/d3d-bindgen"
all="$tool/all.rs"
"$gen" --out "$all" --no-comment --filter \
    Windows.Win32.Graphics.Direct3D12 Windows.Win32.Graphics.Direct3D Windows.Win32.Graphics.Direct3D.Fxc \
    Windows.Win32.Graphics.Dxgi Windows.Win32.Graphics.Dxgi.Common Windows.Win32.Foundation \
    Windows.Win32.System.Threading Windows.Win32.System.LibraryLoader Windows.Win32.UI.WindowsAndMessaging Windows.Win32.Media.Audio Windows.Win32.System.Com Windows.Win32.System.Com.StructuredStorage Windows.Win32.System.Variant \
    >/dev/null 2>&1 || true

python3 -I - "$all" crates/silica-d3d/filter.txt crates/silica-gpu/src crates/silica-gpu/tests crates/silica-shader/src crates/silica-shader/tests crates/silica-hle/src crates/silica-hle/tests <<'PY'
import os, re, sys
all_rs, filter_txt, *dirs = sys.argv[1:]
lines = open(all_rs).read().split('\n')
src = '\n'.join(lines)
# Where each top-level item is defined: its namespace.
depth, stack, defs = 0, [], {}
for i, l in enumerate(lines):
    m = re.match(r'\s*pub mod (\w+) \{', l)
    n = None
    m2 = re.match(r'\s*pub (?:unsafe fn|const|struct|type|union|fn) (\w+)', l)
    if m2:
        n = m2.group(1)
    if 'define_interface!(' in l:
        n = re.match(r'\s*(\w+)', lines[i + 1]).group(1)
    if n and stack and depth == stack[-1][1] + 1 and not n.endswith(('_Vtbl', '_Impl')):
        defs.setdefault(n, '.'.join(s for s, _ in stack))
    if m:
        stack.append((m.group(1), depth))
    depth += l.count('{') - l.count('}')
    while stack and depth <= stack[-1][1]:
        stack.pop()
# Names the crates use.
used = set()
for d in dirs:
    for root, _, files in os.walk(d):
        for f in files:
            if f.endswith('.rs'):
                used |= set(re.findall(r'\b[A-Za-z_]\w*\b', open(os.path.join(root, f)).read()))
want = {defs[b] + '.' + b for n in used for b in [n[:-5] if n.endswith('_Vtbl') else n] if b in defs}
want |= {l.strip() for l in open(filter_txt) if l.strip() and not l.startswith('#')}
# The types the interfaces' methods take.
vt = {m.group(1): m.group(2) for m in re.finditer(r'pub struct (\w+)_Vtbl \{(.*?)\n\s*\}', src, re.S)}
while True:
    names = {w.split('.')[-1] for w in want}
    add = {defs[i] + '.' + i for n in names if n in vt
           for i in set(re.findall(r'\b[A-Za-z_]\w*\b', vt[n])) if i in defs and i not in names}
    if not add:
        break
    want |= add
want = {w for w in want if not w.endswith('.impl')}
open(filter_txt, 'w').write('\n'.join(sorted(want)) + '\n')
print(f'{len(want)} names in {filter_txt}')
PY

# Drop what bindgen does not take, one at a time.
for _ in $(seq 1 60); do
    # shellcheck disable=SC2046
    bad=$("$gen" --out /dev/null --no-comment --filter $(cat crates/silica-d3d/filter.txt) 2>&1 |
        sed -n 's/.*type not found: `\(.*\)`.*/\1/p' | head -1 || true)
    [ -z "$bad" ] && break
    grep -vxF "$bad" crates/silica-d3d/filter.txt > "$tool/filter.tmp" && mv "$tool/filter.tmp" crates/silica-d3d/filter.txt
done
echo "done: build for x86_64-apple-darwin to check"
