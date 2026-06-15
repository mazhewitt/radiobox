# Span-archive exporter image (ship-pi-logs-to-nas-loki).
# Bakes curl + jq + GNU date so the container needs NO network at start and
# cannot crash-loop on a package-mirror outage (the script's apk-install path is
# a no-op when these are present). Built by Container Manager from compose.yml.
FROM alpine:3.21
RUN apk add --no-cache curl jq coreutils
COPY export-spans.sh /usr/local/bin/export-spans.sh
RUN chmod +x /usr/local/bin/export-spans.sh
ENTRYPOINT ["/bin/sh", "/usr/local/bin/export-spans.sh"]
