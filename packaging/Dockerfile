# rattleDB server image. Built from the release binaries (static-pie, no libc needed).
# Context: dist/ with LICENSE, NOTICE, rattled, rdb, zoneinfo/, passwd, group, data/ (empty).
FROM scratch
COPY passwd group /etc/
COPY LICENSE NOTICE /usr/share/doc/rattledb/
COPY zoneinfo/ /usr/share/zoneinfo/
COPY rattled rdb /usr/local/bin/
COPY --chown=65532:65532 data/ /var/lib/rattledb/
USER 65532:65532
VOLUME /var/lib/rattledb
EXPOSE 5432
# Access rules and users are mounted at /etc/rattledb; startup fails closed without them.
ENTRYPOINT ["/usr/local/bin/rattled"]
CMD ["--listen", "0.0.0.0:5432", "--data", "/var/lib/rattledb", "--hba", "/etc/rattledb/hba.conf", "--users", "/etc/rattledb/users.conf"]
