#!/bin/bash
# Sets up a fresh demo mail server on first start, then runs it:
#
# - plain IMAP (143) and submission (587), as only Meron on the demo's
#   private network reaches them
# - mail only between the demo's own accounts: nothing is relayed out
# - the demo domain and its accounts, all with DEMO_MAIL_PASSWORD
# - mail found by any header, not so by default: Meron looks for a
#   conversation's missing messages by Message-ID
#
# The container's store starts empty each time it's created: the demo's
# daily reset is a new container.
set -euo pipefail

: "${DEMO_DOMAIN:?}" "${DEMO_USERS:?}" "${DEMO_MAIL_PASSWORD:?}"
# Only setup.sh uses the admin login, so it can be new on every start.
export STALWART_RECOVERY_ADMIN="admin:$(head -c 18 /dev/urandom | base64 | tr -d '/+=')"
CONFIG=/opt/demo/config.json
READY=/var/lib/stalwart/.demo-ready
API=http://127.0.0.1:8080

jmap() {
	curl -fsS --user "$STALWART_RECOVERY_ADMIN" -H 'Content-Type: application/json' \
		--data-binary @- "$API/jmap/" | tee /tmp/jmap.out
	echo
	# A refused change comes back in a 200 answer.
	if grep -q '"notCreated"\|"notUpdated"\|"error"' /tmp/jmap.out; then
		echo "setup: Stalwart refused a change" >&2
		exit 1
	fi
}

if [ ! -f "$READY" ]; then
	/usr/local/bin/stalwart --config "$CONFIG" &
	server=$!
	for _ in $(seq 60); do
		curl -fs -o /dev/null "$API/" && break
		sleep 0.5
	done

	accounts=""
	for user in $DEMO_USERS; do
		accounts+="\"$user\": {\"@type\": \"User\", \"name\": \"$user\", \"domainId\": \"#domain\",
			\"credentials\": {\"0\": {\"@type\": \"Password\", \"secret\": \"$DEMO_MAIL_PASSWORD\"}}},"
	done

	jmap <<-EOF
		{"using": ["urn:ietf:params:jmap:core", "urn:stalwart:jmap"], "methodCalls": [
		  ["x:Authentication/set", {"update": {"singleton": {"minPasswordStrength": "zero"}}}, "0"],
		  ["x:Imap/set", {"update": {"singleton": {"allowPlainTextAuth": true}}}, "1"],
		  ["x:MtaStageAuth/set", {"update": {"singleton": {"saslMechanisms": {
		    "else": "false", "match": {"0": {"if": "local_port != 25", "then": "[plain, login]"}}}}}}, "2"],
		  ["x:MtaStageRcpt/set", {"update": {"singleton": {"allowRelaying": {"else": "false", "match": {}}}}}, "3"],
		  ["x:NetworkListener/set", {"create": {
		    "imap": {"name": "imap", "bind": {"[::]:143": true}, "protocol": "imap", "useTls": false},
		    "submission": {"name": "submission", "bind": {"[::]:587": true}, "protocol": "smtp", "useTls": false}}}, "4"],
		  ["x:Domain/set", {"create": {"domain": {"name": "$DEMO_DOMAIN"}}}, "5"],
		  ["x:Account/set", {"create": {${accounts%,}}}, "6"],
		  ["x:Search/set", {"update": {"singleton": {"indexEmailFields/headers": true}}}, "7"]
		]}
	EOF

	kill "$server"
	wait "$server" || true
	touch "$READY"
	echo "setup: demo mail server ready for $DEMO_USERS at $DEMO_DOMAIN"
fi

# Listeners added above only bind on start.
unset STALWART_RECOVERY_ADMIN
exec /usr/local/bin/stalwart --config "$CONFIG"
