#!/bin/sh
# Mutations are applied only to an isolated source copy, never the working tree.
set -eu
cd "$(dirname "$0")/.."
root="$PWD"
snapshot="$(mktemp -d "${TMPDIR:-/tmp}/worklog-mutation-source.XXXXXX")"
trap 'rm -rf "$snapshot"' EXIT HUP INT TERM
python3 - "$root" "$snapshot" <<'PY'
import pathlib, shutil, subprocess, sys
root, destination = map(pathlib.Path, sys.argv[1:])
files = subprocess.check_output(['git', 'ls-files', '-co', '--exclude-standard', '-z'], cwd=root)
for raw in files.split(b'\0'):
    if not raw:
        continue
    relative = pathlib.Path(raw.decode())
    source = root / relative
    if not source.is_file():
        continue
    target = destination / relative
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source, target)
PY
# Keep separate campaigns reviewable. Additional selectors extend the scope.
manifest="$snapshot/spikes/gpui-recorder/Cargo.toml"
package=team-up-gpui-spike
# A mutated test binary must never share the application's normal build cache.
mutation_target="${TMPDIR:-/tmp}/worklog-mutation-target"
case "${WORKLOG_MUTATION_SCOPE:-context}" in
  context|access) set -- --file src/context.rs -C --test=context "$@" ;;
  # Disjoint constant flag bits make this single OR-to-XOR mutation equivalent.
  # Proof and review condition: docs/mutation-equivalents.md.
  reader) set -- --file src/reader.rs --exclude-re 'replace \| with \^ in Reader::open$' -C --test=reader -C --test=core "$@" ;;
  storage) set -- --file src/lib.rs --file src/slices/activity/storage.rs --file src/slices/audio/storage.rs -C --test=core -C --test=compression "$@" ;;
  devices) set -- --file src/slices/audio/device_test.rs --file src/setup.rs -C --test=device_inventory "$@" ;;
  shared-audio) manifest="$snapshot/Cargo.toml"; package=team-up; mutation_target="${TMPDIR:-/tmp}/worklog-shared-audio-mutation-target"; set -- --file src/audio.rs "$@" ;;
  *) echo 'WORKLOG_MUTATION_SCOPE must be context, reader, storage, devices, or shared-audio' >&2; exit 2 ;;
esac
report="${WORKLOG_MUTATION_REPORT:-$root/spikes/gpui-recorder/evidence/mutations}"
# cargo-mutants rotates its previous output. Retain compact campaign evidence
# across iterations so caught, unviable, missed, and timed-out results stay distinct.
if test -f "$report/mutants.out/outcomes.json"; then
  mkdir -p "$report/history"
  history="$(mktemp -d "$report/history/campaign.XXXXXX")"
  for result in outcomes.json mutants.json caught.txt missed.txt timeout.txt unviable.txt previously_caught.txt; do
    test ! -f "$report/mutants.out/$result" || cp "$report/mutants.out/$result" "$history/$result"
  done
fi
# Rebuild the package baseline even when the previous campaign left a mutated binary.
# Dependency artifacts stay cached in this dedicated mutation target.
cargo clean --manifest-path "$manifest" --target-dir "$mutation_target" --profile dev --package "$package"
cargo mutants --manifest-path "$manifest" \
  --in-place --no-default-features --profile dev --timeout "${WORKLOG_MUTATION_TIMEOUT:-60}" --build-timeout 300 \
  --output "$report" \
  -C --locked -C --lib \
  -C "--target-dir=$mutation_target" "$@"
