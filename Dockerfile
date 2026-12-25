# syntax=docker/dockerfile:1
# fathom-server with the web app and the client tools backups need. Built from the repository
# root and not published anywhere:
#
#   docker build -t fathom .
#   podman build --format docker -t fathom .      # "docker" keeps the health check
#
# docs/CONTAINER.md says how to run it, and lists what it redistributes and under which licences.

ARG RUST_IMAGE=docker.io/library/rust:1-trixie
ARG NODE_IMAGE=docker.io/library/node:24-trixie-slim
ARG DEBIAN_IMAGE=docker.io/library/debian:trixie-slim
# The newest major of PostgreSQL: its pg_dump reads every older server.
ARG POSTGRES_VERSION=18
# The newest MySQL LTS series: its client reads this and older servers.
ARG MYSQL_SERIES=9.7-lts

# ---- the server and sql-wasm ----------------------------------------------------------------
FROM ${RUST_IMAGE} AS rust
RUN rustup target add wasm32-unknown-unknown \
    && cargo install wasm-bindgen-cli --version 0.2.130 --locked
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY core core
COPY integrations integrations
COPY ui ui
COPY backends backends
COPY apps apps
COPY testing testing
COPY vendor vendor
RUN cargo build --release --locked -p server && apps/sql-wasm/build.sh
COPY LICENSE ./
COPY packaging packaging
RUN packaging/collect-licences.sh /licences "-p server" "-p sql-wasm --target wasm32-unknown-unknown"

# ---- the web app ----------------------------------------------------------------------------
FROM ${NODE_IMAGE} AS web
RUN npm install --global pnpm@10.34.10
WORKDIR /src/web
COPY web/package.json web/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY web ./
COPY --from=rust /src/apps/sql-wasm/pkg ../apps/sql-wasm/pkg
COPY backends/protocol ../backends/protocol
RUN pnpm build && node scripts/licences.mjs /licences

# ---- the MySQL client, from Oracle's repository ---------------------------------------------
# Only `mysql`, `mysqldump` and the authentication plugins are taken: the packages would bring
# server parts with them. The client loads plugins from /usr/lib/mysql/plugin; it needs the OCI
# one even to start a restore on a server, so they are all here (WebAuthn, which wants a
# security key at the client, is not).
FROM ${DEBIAN_IMAGE} AS mysql
ARG MYSQL_SERIES
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl gnupg \
    && curl -fsSL https://repo.mysql.com/RPM-GPG-KEY-mysql-2025 | gpg --dearmor -o /usr/share/keyrings/mysql.gpg \
    && echo "deb [signed-by=/usr/share/keyrings/mysql.gpg] https://repo.mysql.com/apt/debian trixie mysql-${MYSQL_SERIES}" \
        > /etc/apt/sources.list.d/mysql.list \
    && apt-get update \
    && mkdir -p /tmp/debs /mysql/bin /mysql/doc /mysql/plugin && cd /tmp/debs \
    && apt-get download mysql-community-client mysql-community-client-core mysql-community-client-plugins \
    && for deb in *.deb; do dpkg-deb -x "$deb" /tmp/root; done \
    && cp /tmp/root/usr/bin/mysql /tmp/root/usr/bin/mysqldump /mysql/bin/ \
    && for plugin in mysql_native_password authentication_oci_client authentication_ldap_sasl_client \
        authentication_kerberos_client authentication_openid_connect_client; do \
        cp "/tmp/root/usr/lib/mysql/plugin/$plugin.so" /mysql/plugin/; done \
    && cp /tmp/root/usr/share/doc/mysql-community-client/copyright /mysql/doc/ \
    # Its copyright file names no licence text, so say where it and the source are.
    && printf '%s\n' \
        'mysql and mysqldump (MySQL Community Client), unchanged from repo.mysql.com.' \
        'Copyright Oracle and/or its affiliates. GNU GPL version 2.0 with the Universal FOSS' \
        'Exception 1.0: /usr/share/common-licenses/GPL-2, https://oss.oracle.com/licenses/universal-foss-exception/' \
        'Source: https://dev.mysql.com/downloads/ (the version `mysql --version` prints).' \
        > /mysql/doc/NOTICE

# ---- the image ------------------------------------------------------------------------------
FROM ${DEBIAN_IMAGE}
ARG POSTGRES_VERSION
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && install -d /usr/share/postgresql-common/pgdg \
    && curl -fsSL -o /usr/share/postgresql-common/pgdg/apt.postgresql.org.asc \
        https://www.postgresql.org/media/keys/ACCC4CF8.asc \
    && echo "deb [signed-by=/usr/share/postgresql-common/pgdg/apt.postgresql.org.asc] https://apt.postgresql.org/pub/repos/apt trixie-pgdg main" \
        > /etc/apt/sources.list.d/pgdg.list \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
        postgresql-client-${POSTGRES_VERSION} mariadb-client libstdc++6 libtinfo6 \
    && apt-get purge -y --auto-remove curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --user-group --no-create-home --home-dir /nonexistent fathom \
    && install -d -o fathom -g fathom -m 0700 /data \
    && install -d /etc/fathom

COPY --from=mysql /mysql/bin/ /usr/local/bin/
COPY --from=mysql /mysql/plugin/ /usr/lib/mysql/plugin/
COPY --from=mysql /mysql/doc/ /usr/share/doc/fathom/third-party/mysql-client/
COPY --from=rust /src/target/release/fathom-server /usr/local/bin/
COPY --from=rust /licences/ /usr/share/doc/fathom/third-party/
COPY --from=web /src/web/dist/ /usr/share/fathom/web/
COPY --from=web /licences/ /usr/share/doc/fathom/third-party/
COPY LICENSE /usr/share/doc/fathom/

ENV PATH=/usr/lib/postgresql/${POSTGRES_VERSION}/bin:/usr/local/bin:/usr/bin:/bin \
    FATHOM_DATA_DIR=/data \
    FATHOM_CONFIG=/etc/fathom/fathom.toml \
    FATHOM_WEB_DIR=/usr/share/fathom/web \
    FATHOM_SECRET_STORE=memory \
    # A container must listen beyond localhost to be reached. That is left as an explicit
    # choice: the server refuses to start until FATHOM_SERVER_ALLOW_REMOTE=1 says so.
    FATHOM_SERVER_BIND=0.0.0.0:8787

USER 10001:10001
VOLUME /data
EXPOSE 8787
HEALTHCHECK --interval=30s --timeout=10s --start-period=10s CMD ["fathom-server", "healthcheck"]
ENTRYPOINT ["fathom-server"]
