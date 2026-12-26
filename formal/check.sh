#!/bin/sh
# Model-checks formal/ with TLC. after.cfg must pass; each before-*.cfg must
# fail, or the model can no longer see the fault it was written for.
set -eu
cd "$(dirname "$0")"
jar=${TLA2TOOLS_JAR:-.tools/tla2tools.jar}
sum=936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88
if [ ! -f "$jar" ]; then
  mkdir -p "$(dirname "$jar")"
  curl -fsSL -o "$jar.part" https://github.com/tlaplus/tlaplus/releases/download/v1.7.4/tla2tools.jar
  mv "$jar.part" "$jar"
fi
if command -v sha256sum >/dev/null 2>&1; then got=$(sha256sum "$jar"); else got=$(shasum -a 256 "$jar"); fi
[ "${got%% *}" = "$sum" ] || { echo "unexpected tla2tools.jar at $jar" >&2; exit 1; }

states=$(mktemp -d)
trap 'rm -rf "$states"' EXIT
status=0
for module in watch/Watch update/Update window/Window; do
  dir=${module%/*}
  for cfg in "$dir"/*.cfg; do
    name=${cfg##*/}
    out=$states/out.txt
    code=0
    (cd "$dir" && java -XX:+UseParallelGC -cp "$OLDPWD/$jar" tlc2.TLC -workers auto \
      -metadir "$states/$dir-$name" -config "$name" "${module##*/}") >"$out" 2>&1 || code=$?
    # TLC exits 12 for a broken invariant and 13 for a broken property.
    case "$name:$code" in
      after.cfg:0 | before-*:12 | before-*:13) echo "ok   $dir/$name (exit $code)" ;;
      *) echo "FAIL $dir/$name (exit $code)"; cat "$out"; status=1 ;;
    esac
  done
done
exit $status
