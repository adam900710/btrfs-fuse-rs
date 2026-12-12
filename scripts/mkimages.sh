#!/usr/bin/env bash
set -euo pipefail

# scripts/mkimages.sh
# Generate deterministic btrfs test images plus the source tree they were created from.
#
# USAGE: scripts/mkimages.sh [OUTDIR]
# Default OUTDIR: <repo root>/tests/images (derived from script location, not cwd).

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
OUTDIR="${1:-${REPO_ROOT}/tests/images}"
mkdir -p "$OUTDIR"
OUTDIR="$(cd "$OUTDIR" && pwd)"

# Check required tools
REQUIRED_TOOLS=(mkfs.btrfs truncate python3 mkfifo)
MISSING_TOOLS=()
for tool in "${REQUIRED_TOOLS[@]}"; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        MISSING_TOOLS+=("$tool")
    fi
done

if [ ${#MISSING_TOOLS[@]} -ne 0 ]; then
    echo "Error: required tool(s) missing from PATH: ${MISSING_TOOLS[*]}" >&2
    echo "Please ensure mkfs.btrfs, truncate, python3, and mkfifo are installed." >&2
    exit 1
fi

HAVE_BTRFS=0
if command -v btrfs >/dev/null 2>&1; then
    HAVE_BTRFS=1
fi

# Check optional tool: setfattr and whether source filesystem supports user xattrs
HAVE_XATTR=0
if command -v setfattr >/dev/null 2>&1; then
    test_xattr_file="$OUTDIR/.xattr_probe_file_$$"
    test_xattr_dir="$OUTDIR/.xattr_probe_dir_$$"
    touch "$test_xattr_file"
    mkdir -p "$test_xattr_dir"
    if setfattr -n user.test -v probe "$test_xattr_file" >/dev/null 2>&1 && \
       setfattr -n user.test -v probe "$test_xattr_dir" >/dev/null 2>&1; then
        HAVE_XATTR=1
    else
        echo "Warning: source filesystem rejects user xattrs; continuing without xattrs." >&2
    fi
    rm -rf "$test_xattr_file" "$test_xattr_dir"
else
    echo "Warning: 'setfattr' tool not found in PATH; continuing without xattrs." >&2
fi

# Image definitions: name|mkfs options. Each makes OUTDIR/single_dev_fs/<name>.raw
IMAGE_SETS=(
    "single|"
    "zlib|--compress zlib"
    "zstd|--compress zstd"
    "lzo|--compress lzo"
    "subvol|--subvol rw:subvols/sub1 --subvol rw:subvols/sub1/nested --subvol rw:subvols/sub2"
    "csum-xxhash|--csum xxhash"
    "csum-sha256|--csum sha256"
    "csum-blake2|--csum blake2"
    "dup|-d dup -m dup"
)

# Idempotence: clean and recreate OUTDIR/src and the image directory
SRC_DIR="$OUTDIR/src"
IMG_DIR="$OUTDIR/single_dev_fs"
rm -rf "$SRC_DIR" "$IMG_DIR"
mkdir -p "$SRC_DIR" "$IMG_DIR"

echo "Building deterministic source tree at: $SRC_DIR"

# Pre-create special files via required tools
mkdir -p "$SRC_DIR/links"
mkfifo "$SRC_DIR/links/fifo"

mkdir -p "$SRC_DIR/files"
truncate -s 16M "$SRC_DIR/files/sparse"

# Generate source tree content deterministically with python3
python3 - "$SRC_DIR" << 'PYEOF'
import os
import sys
import random

src_dir = sys.argv[1]
rng = random.Random(42)

def pseudo_bytes(count):
    if count == 0:
        return b""
    return rng.getrandbits(count * 8).to_bytes(count, "little")

# 1. empty file 'empty'
open(os.path.join(src_dir, "empty"), "wb").close()

# 2. regular files files/size-<N>
files_dir = os.path.join(src_dir, "files")
os.makedirs(files_dir, exist_ok=True)
for size in [1, 100, 4095, 4096, 4097, 65536, 1048576]:
    fpath = os.path.join(files_dir, f"size-{size}")
    with open(fpath, "wb") as f:
        written = 0
        while written < size:
            chunk = min(size - written, 65536)
            f.write(pseudo_bytes(chunk))
            written += chunk

# 3. files/text-1m: 1 MiB of highly compressible text (repeated lines with a counter)
text_path = os.path.join(files_dir, "text-1m")
with open(text_path, "wb") as f:
    total = 0
    target = 1024 * 1024
    i = 0
    while total < target:
        line = f"Line {i:06d}: Highly compressible repetitive test text for btrfs FUSE.\n".encode("ascii")
        if total + len(line) > target:
            line = line[:target - total]
        f.write(line)
        total += len(line)
        i += 1

# 4. files/sparse: writes at offsets 0, 5 MiB+123, and 16 MiB-10
sparse_path = os.path.join(files_dir, "sparse")
with open(sparse_path, "r+b") as f:
    # offset 0: 64 bytes
    f.seek(0)
    f.write(pseudo_bytes(64))
    # offset 5 MiB + 123: 64 bytes
    f.seek(5 * 1024 * 1024 + 123)
    f.write(pseudo_bytes(64))
    # offset 16 MiB - 10: 10 bytes (ends exactly at 16 MiB)
    f.seek(16 * 1024 * 1024 - 10)
    f.write(pseudo_bytes(10))

# 5. files/zeros-1m: 1 MiB of zero bytes written for real (not sparse)
zeros_path = os.path.join(files_dir, "zeros-1m")
with open(zeros_path, "wb") as f:
    f.write(b"\x00" * (1024 * 1024))

# 6. links: hardlinks, symlinks
links_dir = os.path.join(src_dir, "links")
os.makedirs(links_dir, exist_ok=True)

# hardlinks: links/a and links/b (same inode), plus a hardlink to files/size-4096 named links/c
path_a = os.path.join(links_dir, "a")
with open(path_a, "wb") as f:
    f.write(pseudo_bytes(100))

path_b = os.path.join(links_dir, "b")
os.link(path_a, path_b)

path_c = os.path.join(links_dir, "c")
os.link(os.path.join(files_dir, "size-4096"), path_c)

# symlinks:
# links/sym-short -> ../files/size-100
os.symlink("../files/size-100", os.path.join(links_dir, "sym-short"))

# links/sym-long -> a 3000-character relative target path (dangling is fine)
parts = []
remaining = 3000
while remaining > 0:
    chunk_len = min(remaining, 100)
    if remaining > 100:
        parts.append("d" * (chunk_len - 1))
        remaining -= chunk_len
    else:
        parts.append("d" * chunk_len)
        remaining -= chunk_len
long_target = "/".join(parts)
assert len(long_target) == 3000
assert not long_target.startswith("/")
os.symlink(long_target, os.path.join(links_dir, "sym-long"))

# links/sym-dangling -> /nonexistent
os.symlink("/nonexistent", os.path.join(links_dir, "sym-dangling"))

# 7. manydirs: 2000 small files named f0000 .. f1999
manydirs_dir = os.path.join(src_dir, "manydirs")
os.makedirs(manydirs_dir, exist_ok=True)
for i in range(2000):
    fname = f"f{i:04d}"
    with open(os.path.join(manydirs_dir, fname), "wb") as f:
        f.write(f"file_{i:04d}\n".encode("ascii"))

# 8. names: a file with a 255-byte name, unicode names, hidden file
names_dir = os.path.join(src_dir, "names")
os.makedirs(names_dir, exist_ok=True)

name_255 = "a" * 255
with open(os.path.join(names_dir, name_255), "wb") as f:
    f.write(b"255-byte filename content\n")

for uname in ["héllo", "日本語", "emoji-🙂"]:
    with open(os.path.join(names_dir, uname), "wb") as f:
        f.write(f"unicode content: {uname}\n".encode("utf-8"))

with open(os.path.join(names_dir, ".hidden file"), "wb") as f:
    f.write(b"hidden file content\n")

# 9. nested/a/b/c/d/e/file (deep nesting with one small file)
nested_dir = os.path.join(src_dir, "nested", "a", "b", "c", "d", "e")
os.makedirs(nested_dir, exist_ok=True)
with open(os.path.join(nested_dir, "file"), "wb") as f:
    f.write(b"nested file content\n")

# 10. modes: perm/mode-0600, perm/mode-0755, perm/mode-4755, perm/dir-0700/ containing a file
perm_dir = os.path.join(src_dir, "perm")
os.makedirs(perm_dir, exist_ok=True)
for name, mode in [("mode-0600", 0o600), ("mode-0755", 0o755), ("mode-4755", 0o4755)]:
    fpath = os.path.join(perm_dir, name)
    with open(fpath, "wb") as f:
        f.write(f"mode file {name}\n".encode("ascii"))
    os.chmod(fpath, mode)

dir_0700 = os.path.join(perm_dir, "dir-0700")
os.makedirs(dir_0700, exist_ok=True)
with open(os.path.join(dir_0700, "file"), "wb") as f:
    f.write(b"file inside dir-0700\n")
os.chmod(dir_0700, 0o700)

# 11. subvols: subvols/sub1/, subvols/sub1/nested/, subvols/sub2/
subvols_dir = os.path.join(src_dir, "subvols")
for sdir in ["sub1", "sub1/nested", "sub2"]:
    p = os.path.join(subvols_dir, sdir)
    os.makedirs(p, exist_ok=True)
    with open(os.path.join(p, "file"), "wb") as f:
        f.write(f"subvol file in {sdir}\n".encode("ascii"))
PYEOF

# Set xattrs if supported
if [ "$HAVE_XATTR" -eq 1 ]; then
    setfattr -n user.test -v "hello" "$SRC_DIR/files/size-100"
    setfattr -n user.empty -v "" "$SRC_DIR/files/size-100"
    setfattr -n user.dirattr -v "dirvalue" "$SRC_DIR/nested/a"
fi

# Normalize all timestamps to fixed value (deterministic mtimes)
python3 - "$SRC_DIR" << 'PYEOF'
import os
import sys

src_dir = sys.argv[1]
FIXED_TIME = 1735689600  # 2025-01-01 00:00:00 UTC

# Traverse bottom-up so updating child timestamps doesn't alter parent directory mtime
for dirpath, dirnames, filenames in os.walk(src_dir, topdown=False):
    for fname in filenames:
        p = os.path.join(dirpath, fname)
        try:
            os.utime(p, (FIXED_TIME, FIXED_TIME), follow_symlinks=False)
        except OSError:
            pass
    for dname in dirnames:
        p = os.path.join(dirpath, dname)
        try:
            os.utime(p, (FIXED_TIME, FIXED_TIME), follow_symlinks=False)
        except OSError:
            pass

try:
    os.utime(src_dir, (FIXED_TIME, FIXED_TIME), follow_symlinks=False)
except OSError:
    pass

# Ensure mode-4755 retains setuid bit
mode_4755 = os.path.join(src_dir, "perm", "mode-4755")
if os.path.exists(mode_4755):
    try:
        os.chmod(mode_4755, 0o4755)
    except OSError:
        pass

# Ensure perm/dir-0700 retains 0700
dir_0700 = os.path.join(src_dir, "perm", "dir-0700")
if os.path.exists(dir_0700):
    try:
        os.chmod(dir_0700, 0o700)
    except OSError:
        pass
PYEOF

# Export environment variables for deterministic mkfs.btrfs execution
export SOURCE_DATE_EPOCH=1735689600

RESULTS=()
FAILED_SETS=()

echo "Generating btrfs images in: $IMG_DIR"

for item in "${IMAGE_SETS[@]}"; do
    IFS='|' read -r name opts <<< "$item"
    image="$IMG_DIR/$name.raw"
    truncate -s 512M "$image"

    opts_array=()
    if [ -n "$opts" ]; then
        read -r -a opts_array <<< "$opts"
    fi

    echo "Creating image '$name'..."
    mkfs_status="OK"
    check_status="N/A"

    if ! mkfs.btrfs -f -K -q ${opts_array[@]+"${opts_array[@]}"} \
            --rootdir "$SRC_DIR" "$image"; then
        echo "Error: mkfs.btrfs failed for image '$name'" >&2
        mkfs_status="FAIL"
        FAILED_SETS+=("$name (mkfs failed)")
    elif [ "$HAVE_BTRFS" -eq 1 ]; then
        echo -n "btrfs check --readonly on $name: "
        if btrfs check --readonly "$image" >/dev/null 2>&1; then
            echo "PASS"
            check_status="PASS"
        else
            echo "FAIL"
            check_status="FAIL"
            FAILED_SETS+=("$name (btrfs check failed)")
        fi
    else
        echo "btrfs check --readonly on $name: FAIL (btrfs tool not found in PATH)" >&2
        check_status="FAIL"
        FAILED_SETS+=("$name (btrfs check missing)")
    fi

    RESULTS+=("$name|$mkfs_status|$check_status")
done

# Summary table
echo ""
echo "================================================================================"
printf "%-18s %-12s %-12s\n" "Image" "mkfs.btrfs" "btrfs check"
printf "%-18s %-12s %-12s\n" "------------------" "------------" "-----------"
for res in "${RESULTS[@]}"; do
    IFS='|' read -r r_name r_mkfs r_check <<< "$res"
    printf "%-18s %-12s %-12s\n" "$r_name" "$r_mkfs" "$r_check"
done
echo "================================================================================"

if [ ${#FAILED_SETS[@]} -ne 0 ]; then
    echo "" >&2
    echo "Summary of failures:" >&2
    for f in "${FAILED_SETS[@]}"; do
        echo "  - $f" >&2
    done
    exit 1
else
    echo ""
    echo "All images generated and verified successfully."
    exit 0
fi
