#!/bin/sh
# Installs or upgrades monitor-agent for the current macOS login.
set -eu
umask 077

die() { printf '%s\n' "$*" >&2; exit 1; }

validate_config() {
	case "$download_server" in *[[:space:]]*) die "invalid hub address" ;; esac
	printf '%s\n' "$download_server" | LC_ALL=C grep -Eq '^https://[A-Za-z0-9.-]+(:[0-9]+)?$|^http://(127\.0\.0\.1|\[::1\]|localhost)(:[0-9]+)?$' ||
		die "use an HTTPS hub address (HTTP is allowed only on loopback)"
	case "$token" in "" | *[!a-zA-Z0-9_-]*) die "give the node token from the Hub panel" ;; esac
}

server='' token='' interval='' upgrade=0
while [ "$#" -gt 0 ]; do
	case "$1" in
		--server | --token | --interval) [ "$#" -ge 2 ] || die "missing value for $1" ;;
	esac
	case "$1" in
		--server) server=${2%/} ;;
		--token) token=$2 ;;
		--interval) interval=$2 ;;
		--upgrade) upgrade=1; shift; continue ;;
		*) die "unknown option: $1" ;;
	esac
	shift 2
done
[ "$upgrade" -eq 0 ] || [ -z "$token" ] || die "--upgrade reuses the installed token; omit --token"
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
download_server=$server
if [ "$upgrade" -eq 1 ]; then
	[ -d "$root" ] || die "no Agent is installed for this user; use the macOS command from the Hub panel"
else
	validate_config
	mkdir -p "$root" "$agents"
fi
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

read_plist() { /usr/libexec/PlistBuddy -c "Print $1" "$plist" 2>/dev/null; }
installed_managed=0
interval_flag=1
interval_value=2
if [ -f "$plist" ] && [ "$(read_plist :ProgramArguments:1 || true)" = --supervise-agent-updates ]; then
	installed_managed=1
	interval_flag=2
	interval_value=3
fi
if [ "$upgrade" -eq 1 ]; then
	[ -f "$bin" ] && [ -f "$plist" ] ||
		die "no Agent is installed for this user; use the macOS command from the Hub panel"
	[ "$(read_plist :ProgramArguments:0 || true)" = "$bin" ] ||
		die "the installed LaunchAgent does not reference $bin"
	if [ -z "$download_server" ]; then
		download_server=$(read_plist :EnvironmentVariables:MONITOR_SERVER) || die "the installed LaunchAgent has no Hub address"
	fi
	token=$(read_plist :EnvironmentVariables:MONITOR_TOKEN) || die "the installed LaunchAgent has no node token"
	validate_config
else
	if [ -z "$interval" ] && [ -f "$plist" ]; then
		interval=$(read_plist ":ProgramArguments:$interval_value" || true)
	fi
	interval=${interval:-1}
fi
if [ -n "$interval" ]; then
	case "$interval" in *[!0-9]*) die "--interval must be between 1 and 3600" ;; esac
	[ "$interval" -ge 1 ] && [ "$interval" -le 3600 ] || die "--interval must be between 1 and 3600"
fi

candidate=$(mktemp "$root/.agent.XXXXXX")
headers=$(mktemp "$root/.headers.XXXXXX")
curl -q -fsS --retry 2 --connect-timeout 10 --max-time 120 --proto '=http,https' \
	-D "$headers" -o "$candidate" "$download_server/agent/$target" ||
	die "could not download the Agent from $download_server"
expected=$(awk 'tolower($1) == "x-checksum-sha256:" { sub(/\r$/, "", $2); print tolower($2) }' "$headers")
actual=$(shasum -a 256 "$candidate" | awk '{print $1}')
[ "${#expected}" -eq 64 ] && [ "$actual" = "$expected" ] || die "the Agent download failed its SHA-256 check"
chmod 700 "$candidate"
version=$("$candidate" --version) || die "the downloaded Agent cannot run on this Mac"
managed=0
managed_argument=''
if [ "$("$candidate" --managed-upgrade-capability 2>/dev/null || true)" = desktop-supervisor-v1 ]; then
	managed=1
	managed_argument='<string>--supervise-agent-updates</string>'
fi

xml() { printf '%s' "$1" | sed 's/&/\&amp;/g; s/</\&lt;/g; s/>/\&gt;/g'; }
definition=$(mktemp "$agents/.monitor-agent.XXXXXX")
if [ "$upgrade" -eq 1 ]; then
	cat "$plist" >"$definition"
	if [ -n "$server" ]; then
		/usr/libexec/PlistBuddy -c "Set :EnvironmentVariables:MONITOR_SERVER $server" "$definition"
	fi
	if [ -n "$interval" ]; then
		[ "$(read_plist ":ProgramArguments:$interval_flag" || true)" = --interval ] ||
			die "the installed LaunchAgent has no reporting interval to replace"
		/usr/libexec/PlistBuddy -c "Set :ProgramArguments:$interval_value $interval" "$definition"
	fi
	if [ "$installed_managed" -ne "$managed" ]; then
		if [ "$managed" -eq 1 ]; then
			/usr/libexec/PlistBuddy -c 'Add :ProgramArguments:1 string --supervise-agent-updates' "$definition"
		else
			/usr/libexec/PlistBuddy -c 'Delete :ProgramArguments:1' "$definition"
		fi
	fi
else
	cat >"$definition" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>$label</string>
  <key>ProgramArguments</key><array>
    <string>$(xml "$bin")</string>$managed_argument<string>--interval</string><string>$interval</string>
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
fi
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
