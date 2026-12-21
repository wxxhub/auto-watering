FROM python:3.11-alpine

RUN apk add --no-cache mosquitto mosquitto-clients tzdata && \
    cp /usr/share/zoneinfo/Asia/Shanghai /etc/localtime && \
    echo "Asia/Shanghai" > /etc/timezone

WORKDIR /app
COPY tools/mqtt_logger.py /app/tools/mqtt_logger.py
COPY tools/dashboard.py /app/tools/dashboard.py
COPY tools/docker/mosquitto.conf /etc/mosquitto/mosquitto.conf
COPY tools/docker/entrypoint.sh /app/entrypoint.sh
RUN chmod +x /app/entrypoint.sh /app/tools/mqtt_logger.py

ENV WATERING_ROOT=/data
ENV MQTT_HOST=127.0.0.1
ENV MQTT_PORT=1883

EXPOSE 1883 8787
ENTRYPOINT ["/app/entrypoint.sh"]
