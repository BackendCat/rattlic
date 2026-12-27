#!/bin/bash
# Prints the licences of all code by others that a built program contains.
# Usage: tools/licenses.sh
# Rattle's library is linked into each program. Not every part of it is in this one, but all its licences are given, since
# that is simpler to keep true than a choice.
set -euo pipefail

unset CDPATH
cd "$(dirname "$0")/.."
upstream=.cache/upstream

echo "The program is under the MIT license, in the file LICENSE beside this one."
echo "It contains code by others, under the licenses below."

# The same text often lies in several folders.
declare -A printed
print() {
  hash=$(sha256sum < "$2")
  printf '\n%s\n%s\n\n' "$(printf '=%.0s' {1..80})" "$1"
  if [[ -n ${printed[$hash]:-} ]]; then
    echo "The same text as for ${printed[$hash]}."
    return
  fi
  printed[$hash]=$1
  cat "$2"
}
print "BackendCat/passhash" hashing/licenses/passhash-MIT
print "RustCrypto, from which the cryptography was ported: hmac" hashing/licenses/hmac-MIT
for crate in pbkdf2 salsa20 scrypt sha2; do print "RustCrypto: $crate" "hashing/licenses/$crate-MIT"; done
for crate in aes ctr poly1305; do print "RustCrypto: $crate" "sealing/licenses/$crate-MIT"; done
print "rattle-tls, https://github.com/mikekelly/rattle-tls: the definition of AES" sealing/third_party/rattle-tls/LICENSE
print "rattle-tls: NOTICE" sealing/third_party/rattle-tls/NOTICE
print "restic/chunker, https://github.com/restic/chunker, from which the cutting of files was ported" chunking/licenses/restic-chunker-BSD-2-Clause
print "Go, https://go.dev, from which the list of characters that it prints was taken" store/licenses/go-BSD-3-Clause
print "zstd-decoder, https://github.com/olivetty/zstd-decoder" third_party/zstd_decoder/LICENSE
print "zstd-decoder: the parts that follow libzstd" third_party/zstd_decoder/LICENSE-LIBZSTD
print "Rattle, https://github.com/anthropics/rattle" $upstream/LICENSE
print "Rattle: NOTICE" $upstream/NOTICE
print "Rattle: rattle/NOTICE" $upstream/rattle/NOTICE

# Rattle's notice names these projects for files of its library too. Their licences lie apart from it.
others=(bumpalo crossbeam fdlibm flume rustix)
folders=("$upstream/rattle/library" "${others[@]/#/$upstream/rattle/third_party/}")
files=$(find "${folders[@]}" -type f -path '*/third_party/*' ! -name '*.rt' \
  \( -iname '*license' -o -iname 'license*' -o -iname 'copying*' -o -iname 'copyright*' -o -iname 'notice*' -o -iname 'unlicense' \) | LC_ALL=C sort)
while IFS= read -r file; do
  print "Rattle: ${file#"$upstream/"}" "$file"
done <<< "$files"
