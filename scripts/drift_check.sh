#!/usr/bin/env bash
# Fast deterministic drift check keeping schemas, fuzz CI matrix, guide.examples,
# README counts, and badges in lockstep with the repository.
set -euo pipefail
cd "$(dirname "$0")/.."

lust_bin="${1:-target/debug/lust}"
[[ -x "$lust_bin" ]] || { echo "drift_check: missing $lust_bin" >&2; exit 1; }

# 1. Exact checked-in schema set.
expected_schemas="check.schema.json
explain.schema.json
fix.schema.json
guide.schema.json
inspect.schema.json
patch.schema.json
test.schema.json"
actual_schemas="$(ls schemas/*.schema.json | xargs -n1 basename | sort)"
if [[ "$actual_schemas" != "$expected_schemas" ]]; then
  echo "drift_check: schemas/ mismatch" >&2
  diff -u <(printf '%s\n' "$expected_schemas") <(printf '%s\n' "$actual_schemas") >&2
  exit 1
fi

# 2. fuzz/Cargo.toml [[bin]] targets match .github/workflows/fuzz.yml matrix.
cargo_fuzz="$(awk '/^\[\[bin\]\]/{want=1;next} want && /^name = "/{gsub(/^name = "|"$/,""); print; want=0}' fuzz/Cargo.toml | sort)"
ci_fuzz="$(awk '/target: \[/{gsub(/.*\[|\].*/,""); gsub(/, */,"\n"); print}' .github/workflows/fuzz.yml | sort)"
if [[ "$cargo_fuzz" != "$ci_fuzz" ]]; then
  echo "drift_check: fuzz/Cargo.toml targets differ from .github/workflows/fuzz.yml" >&2
  diff -u <(printf '%s\n' "$cargo_fuzz") <(printf '%s\n' "$ci_fuzz") >&2
  exit 1
fi

# 3. guide.examples stays compact and non-empty.
ex_count="$("$lust_bin" guide --section examples --json | jq -r '.data | length')"
ex_bad="$("$lust_bin" guide --section examples --json | jq -r '.data | to_entries | map(select((.value | type) != "string" or (.value | length) == 0)) | length')"
if [[ "$ex_count" -lt 17 || "$ex_bad" -ne 0 ]]; then
  echo "drift_check: guide.examples invalid (count=$ex_count, bad=$ex_bad)" >&2
  exit 1
fi

# 4. Documented std/example/host counts stay synced with README.md and tests.svg.
std_mods="$(ls std/*.lust | wc -l | tr -d ' ')"
std_tests="$(grep -c '^(deftest ' std/*.lust | awk -F: '{s+=$2} END{print s}')"
pkg_count="$(find examples -mindepth 1 -maxdepth 1 -type d | wc -l | tr -d ' ')"
standalone_count="$(ls examples/*.lust | wc -l | tr -d ' ')"
wgpu_tests="$(grep -c '^[[:space:]]*#[[]test[]]' host/lust-wgpu/src/lib.rs)"
http_tests="$(grep -c '^[[:space:]]*#[[]test[]]' host/lust-http/src/lib.rs)"
host_tests="$((wgpu_tests + http_tests))"
e2e_tests="$(grep -cF '#[test]' tests/end_to_end/*.rs tests/end_to_end.rs | awk -F: '{s+=$2} END{print s}')"

grep -q "\`${std_mods}\` modules, \`${std_tests}\` inline \`deftest\`s" README.md || {
  echo "drift_check: README.md std count out of sync (expected ${std_mods} modules, ${std_tests} deftests)" >&2
  exit 1
}
grep -q "${standalone_count} standalone \`.lust\` programs" README.md || {
  echo "drift_check: README.md standalone example count out of sync (expected ${standalone_count})" >&2
  exit 1
}
grep -q "all ${pkg_count} multi-file packages" README.md || {
  echo "drift_check: README.md multi-file package count out of sync (expected ${pkg_count})" >&2
  exit 1
}
grep -q "${host_tests} host · ${std_tests} std" assets/badges/tests.svg || {
  echo "drift_check: assets/badges/tests.svg out of sync (expected ${host_tests} host · ${std_tests} std)" >&2
  exit 1
}
grep -q "· ${e2e_tests} e2e ·" assets/badges/tests.svg || {
  echo "drift_check: assets/badges/tests.svg e2e count out of sync (expected ${e2e_tests})" >&2
  exit 1
}

# 5. Vendored host sources in cli/new.rs cover every host source file, so
# `lust new --webgpu` scaffolds cannot drift behind host/ refactors.
vendored=0
for host_src in host/lust-wgpu/src/*.rs host/lust-game/src/*.rs; do
  grep -qF "include_str!(\"../../${host_src}\")" src/cli/new.rs || {
    echo "drift_check: ${host_src} is not embedded in src/cli/new.rs" >&2
    exit 1
  }
  grep -qF "\"${host_src}\"" src/cli/new.rs || {
    echo "drift_check: ${host_src} has no vendored write entry in src/cli/new.rs" >&2
    exit 1
  }
  vendored=$((vendored + 1))
done

echo "drift_check ok: schemas=7 fuzz=$(echo "$cargo_fuzz" | wc -l | tr -d ' ') examples=${ex_count} std=${std_mods}/${std_tests} pkgs=${pkg_count} host=${host_tests} vendored=${vendored}"
