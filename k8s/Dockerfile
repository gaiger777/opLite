# One image per component (COMPONENT = a directory under cmd/: orbivisor-csi, orbivisor-ccm,
# orbivisor-capi). Static Go binary on distroless (non-root; the CSI node plugin runs privileged by
# its DaemonSet, not by the image). Multi-arch: docker buildx --platform linux/amd64,linux/arm64.
# Base images are pinned in versions.env (make images passes them).
ARG GO_IMAGE=golang:1.26.11-bookworm
ARG DISTROLESS_IMAGE=gcr.io/distroless/static-debian12:nonroot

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

FROM ${DISTROLESS_IMAGE}
COPY --from=build /out/component /usr/local/bin/component
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/component"]
