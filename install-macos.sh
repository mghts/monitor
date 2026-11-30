#!/bin/sh
# Installs monitor-agent for the current macOS login.
set -eu
umask 077

die() { printf '%s\n' "$*" >&2; exit 1; }

server='' token='' interval=''
while [ "$#" -gt 0 ]; do
	[ "$#" -ge 2 ] || die "missing value for $1"
	case "$1" in
		--server) server=${2%/} ;;
		--token) token=$2 ;;
		--interval) interval=$2 ;;
		*) die "unknown option: $1" ;;
	esac
	shift 2
done
case "$server" in *[[:space:]]*) die "invalid hub address" ;; esac
printf '%s\n' "$server" | LC_ALL=C grep -Eq '^https://[A-Za-z0-9.-]+(:[0-9]+)?$|^http://(127\.0\.0\.1|\[::1\]|localhost)(:[0-9]+)?$' ||
	die "use an HTTPS hub address (HTTP is allowed only on loopback)"
case "$token" in "" | *[!a-zA-Z0-9_-]*) die "give the node token from the Hub panel" ;; esac
[ "$(uname -s)" = Darwin ] || die "this installer is for macOS"
uid=$(id -u)
[ "$uid" -ne 0 ] || die "run this in Terminal as the logged-in user, without sudo"
case "$(uname -m):$(sysctl -n hw.optional.arm64 2>/dev/null || true)" in
	arm64:* | x86_64:1) target=aarch64-apple-darwin ;;
	x86_64:*) target=x86_64-apple-darwin ;;
	*) die "unsupported macOS architecture" ;;
esac

label=io.github.mghts.monitor-agent
domain=gui/$uid
service=$domain/$label
launchctl print "$domain" >/dev/null 2>&1 || die "run this from a logged-in macOS desktop session"
root="$HOME/Library/Application Support/Monitor Agent"
agents="$HOME/Library/LaunchAgents"
bin="$root/monitor-agent"
plist="$agents/$label.plist"
lock="$root/install.lock"
mkdir -p "$root" "$agents"
shlock -f "$lock" -p "$$" || die "another Agent installation is in progress"
candidate='' headers='' definition=''
had_bin=0 had_plist=0 was_running=0 activating=0
rollback() {
	launchctl bootout "$service" >/dev/null 2>&1 || true
	if [ "$had_bin" -eq 1 ]; then
		mv -f "$root/previous-agent" "$bin" || return 1
	elif [ -f "$bin" ]; then
		mv -f "$bin" "$root/failed-agent" || return 1
	fi
	if [ "$had_plist" -eq 1 ]; then
		mv -f "$root/previous.plist" "$plist" || return 1
		if [ "$was_running" -eq 1 ]; then launchctl bootstrap "$domain" "$plist" || return 1; fi
	elif [ -f "$plist" ]; then
		mv -f "$plist" "$root/failed.plist" || return 1
	fi
}
cleanup() {
	if [ "$activating" -eq 1 ]; then
		rollback || printf 'could not restore the previous Agent installation\n' >&2
	fi
	[ -z "$candidate" ] || rm -f "$candidate"
	[ -z "$headers" ] || rm -f "$headers"
	[ -z "$definition" ] || rm -f "$definition"
	rm -f "$lock"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

if [ -z "$interval" ] && [ -f "$plist" ]; then
	interval=$(/usr/libexec/PlistBuddy -c 'Print :ProgramArguments:2' "$plist" 2>/dev/null || true)
fi
interval=${interval:-1}
case "$interval" in *[!0-9]*) die "--interval must be between 1 and 3600" ;; esac
[ "$interval" -ge 1 ] && [ "$interval" -le 3600 ] || die "--interval must be between 1 and 3600"

candidate=$(mktemp "$root/.agent.XXXXXX")
headers=$(mktemp "$root/.headers.XXXXXX")
curl -fsS --retry 2 --connect-timeout 10 --max-time 120 --proto '=http,https' \
	-D "$headers" -o "$candidate" "$server/agent/$target" ||
	die "could not download the Agent from $server"
expected=$(awk 'tolower($1) == "x-checksum-sha256:" { sub(/\r$/, "", $2); print tolower($2) }' "$headers")
actual=$(shasum -a 256 "$candidate" | awk '{print $1}')
[ "${#expected}" -eq 64 ] && [ "$actual" = "$expected" ] || die "the Agent download failed its SHA-256 check"
chmod 700 "$candidate"
version=$("$candidate" --version) || die "the downloaded Agent cannot run on this Mac"

xml() { printf '%s' "$1" | sed 's/&/\&amp;/g; s/</\&lt;/g; s/>/\&gt;/g'; }
definition=$(mktemp "$agents/.monitor-agent.XXXXXX")
cat >"$definition" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>$label</string>
  <key>ProgramArguments</key><array>
    <string>$(xml "$bin")</string><string>--interval</string><string>$interval</string>
  </array>
  <key>EnvironmentVariables</key><dict>
    <key>MONITOR_SERVER</key><string>$(xml "$server")</string>
    <key>MONITOR_TOKEN</key><string>$(xml "$token")</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>10</integer>
  <key>StandardOutPath</key><string>$(xml "$root/agent.log")</string>
  <key>StandardErrorPath</key><string>$(xml "$root/agent.log")</string>
</dict></plist>
EOF
plutil -lint "$definition" >/dev/null

if [ -f "$bin" ]; then
	cp -p "$bin" "$root/previous-agent"
	had_bin=1
fi
if [ -f "$plist" ]; then
	cp -p "$plist" "$root/previous.plist"
	had_plist=1
fi
if launchctl print "$service" >/dev/null 2>&1; then
	was_running=1
fi
activating=1
if [ "$was_running" -eq 1 ] && ! launchctl bootout "$service"; then
	activating=0
	die "could not stop the previous Agent launch job"
fi
mv -f "$candidate" "$bin"
mv -f "$definition" "$plist"
launchctl bootstrap "$domain" "$plist" || die "could not load the Agent launch job"
activating=0
printf 'monitor-agent %s installed for the current user\n' "$version"
