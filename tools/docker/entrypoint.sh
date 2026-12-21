#!/bin/sh
set -e
mkdir -p /data/docs /data/mosquitto /data/ota

# 1. Start Mosquitto broker in background
mosquitto -c /etc/mosquitto/mosquitto.conf &
sleep 1

# 2. Start MQTT telemetry collector (CSV + JSONL + backfill)
python3 /app/tools/mqtt_logger.py &

# 3. Foreground Grafana-style dashboard + OTA file server on :8787
exec python3 /app/tools/dashboard.py --host 0.0.0.0 --port 8787
