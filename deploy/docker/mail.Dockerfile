# Send-only BiGit mail relay: Exim on the pinned Wolfi base used by the other images.
# Build context: deploy/docker/mail
FROM cgr.dev/chainguard/wolfi-base:latest@sha256:bfabb3bc945076de490603cd5bd0592c5cc1ae32b5f98450816754a08bd0ab3b
RUN apk add --no-cache exim=4.100.3-r0 openssl ca-certificates && \
    addgroup -S -g 10025 exim && \
    adduser -S -D -H -u 10025 -G exim -h /var/spool/exim exim && \
    chmod 0755 /usr/bin/exim /usr/sbin/exim && \
    rm -f /etc/exim/exim.conf /usr/bin/sendmail /usr/bin/rmail /usr/bin/rsmtp && \
    install -d -m 0750 -o 10025 -g 10025 /var/spool/exim && \
    install -d -m 0755 /var/log/exim && \
    for log in main reject panic; do ln -s /dev/stderr "/var/log/exim/${log}log"; done
COPY --chmod=0644 exim.conf /etc/exim/exim.conf
COPY --chmod=0755 mail-setup.sh /usr/local/bin/mail-setup
RUN exim -bV
USER 10025:10025
ENTRYPOINT ["/usr/bin/exim"]
CMD ["-bdf", "-q1m"]
