FROM ubuntu:24.04

ARG BUILDER_UID=1000
ARG BUILDER_GID=1000
ARG BUILDER_HOME=/home/builder

ENV DEBIAN_FRONTEND=noninteractive
ENV HOME=${BUILDER_HOME}
ENV CARGO_HOME=${BUILDER_HOME}/.cargo
ENV RUSTUP_HOME=${BUILDER_HOME}/.rustup
ENV PATH=${BUILDER_HOME}/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        build-essential \
        ca-certificates \
        curl \
        git \
        libasound2-dev \
        libdbus-1-dev \
        pkg-config \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p "${BUILDER_HOME}/.cargo/registry" "${BUILDER_HOME}/.cargo/git" "${BUILDER_HOME}/.rustup" \
    && chown -R "${BUILDER_UID}:${BUILDER_GID}" "${BUILDER_HOME}"

# Use numeric identities instead of creating a named account. The base Ubuntu
# image may already contain UID/GID 1000 (for example, its default ubuntu user),
# which commonly matches the developer account on the host. Numeric USER keeps
# mounted workspace and Cargo cache ownership aligned without useradd collisions.
USER ${BUILDER_UID}:${BUILDER_GID}
WORKDIR /workspace

RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --no-modify-path --profile minimal \
    && rustup toolchain install stable --profile minimal

CMD ["bash"]
