#!/usr/bin/env bash
# Tests the download of scripts/install-pinned-tool.sh against a local server
# that first answers 503.
set -euo pipefail
cd "$(dirname "$0")/.."
unset GITHUB_ACTIONS
work="$(mktemp -d)"
python3 - "$work" <<'P' &
import http.server, os, sys
seen = {}
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        n = seen[self.path] = seen.get(self.path, 0) + 1
        ok = self.path == "/good" or (self.path == "/flaky" and n > 2)
        self.send_response(200 if ok else 503)
        self.end_headers()
        self.wfile.write(b"content" if ok else b"echo this must never run")
    def log_message(self, *a): pass
s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
open(sys.argv[1] + "/port.part", "w").write(str(s.server_port))
os.rename(sys.argv[1] + "/port.part", sys.argv[1] + "/port")
s.serve_forever()
P
server=$!
trap 'kill $server; wait $server 2>/dev/null || true; rm -rf "$work"' EXIT
for _ in $(seq 100); do [ -f "$work/port" ] && break; sleep 0.1; done
base="http://127.0.0.1:$(cat "$work/port")"
sum=ed7002b439e9ac845f22357d822bac1444730fbdb6016d3ec9432297b9ec9f73 # of "content"

# expect <name> <exit code> <file afterwards: yes|no> <text in the output> <path> <checksum>
expect() {
  local code=0 out file=no to="$work/${1//[ ,]/-}"
  out="$(
    source scripts/install-pinned-tool.sh
    curl_options=(--proto '=http' --retry-delay 1)
    archive="$to" url="$base$5" want="$6"
    download 2>&1
  )" || code=$?
  [ -f "$to" ] && file=yes
  if [ "$code" = "$2" ] && [ "$file" = "$3" ] && [[ "$out" == *"$4"* ]] && [ ! -e "$to.part" ]; then
    echo "ok: $1"
  else
    echo "FAILED: $1: exit $code, file $file: $out"
    return 1
  fi
}
cases=()
expect "a good file" 0 yes "" /good "$sum" & cases+=($!)
expect "503 twice, then good" 0 yes "" /flaky "$sum" & cases+=($!)
expect "503 every time" 1 no "could not download $base/down, after 5 retries" /down "$sum" & cases+=($!)
expect "a changed file" 1 no "was not used" /good "${sum/ed70/0000}" & cases+=($!)
failed=0
for case in "${cases[@]}"; do wait "$case" || failed=1; done
if scripts/install-pinned-tool.sh something-else > "$work/other" 2>&1 || ! grep -q "no pinned something-else" "$work/other"; then
  echo "FAILED: an unknown tool: $(cat "$work/other")"
  failed=1
else
  echo "ok: an unknown tool"
fi
exit $failed
