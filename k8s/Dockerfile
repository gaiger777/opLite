# One image per component (COMPONENT = a directory under cmd/: orbivisor-csi, orbivisor-ccm,
# orbivisor-capi). Static Go binary on distroless (non-root); the CSI node plugin's image is the
# csi-node stage below. Multi-arch: docker buildx --platform linux/amd64,linux/arm64.
# Base images are pinned in versions.env (make images passes them).
ARG GO_IMAGE=golang:1.26.12-bookworm
ARG DISTROLESS_IMAGE=gcr.io/distroless/static-debian12:nonroot
ARG NODE_BASE_IMAGE=debian:bookworm-slim

FROM --platform=$BUILDPLATFORM ${GO_IMAGE} AS build
ARG TARGETOS
ARG TARGETARCH
ARG COMPONENT
ARG VERSION=dev
WORKDIR /src
COPY go.mod go.sum* ./
RUN go mod download && go mod verify
COPY . .
RUN test -n "$COMPONENT" && test -d "cmd/$COMPONENT" && \
    CGO_ENABLED=0 GOOS=$TARGETOS GOARCH=$TARGETARCH \
    go build -trimpath -ldflags "-s -w -X main.version=${VERSION}" -o /out/component "./cmd/$COMPONENT"

# The CSI node plugin (orbivisor-csi-node, --target csi-node with COMPONENT=orbivisor-csi): the same
# binary with the tools k8s.io/mount-utils runs — blkid, mkfs.ext4/xfs, fsck, mount, resize2fs,
# xfs_growfs. Root, privileged by its DaemonSet.
FROM ${NODE_BASE_IMAGE} AS csi-node
RUN apt-get update && \
    apt-get install -y --no-install-recommends e2fsprogs xfsprogs util-linux mount && \
    rm -rf /var/lib/apt/lists/*
COPY --from=build /out/component /usr/local/bin/orbivisor-csi
ENTRYPOINT ["/usr/local/bin/orbivisor-csi"]

FROM ${DISTROLESS_IMAGE}
COPY --from=build /out/component /usr/local/bin/component
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/component"]
