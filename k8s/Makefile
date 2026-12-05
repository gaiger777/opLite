# Kubernetes integration (plan 88): CSI driver, cloud controller manager, Cluster API provider.
# `make check` is what CI's k8s job runs; `make test-devserver` needs cargo (it builds the dev server
# and the OpenAPI document). Images are built, never pushed.

include versions.env

ROOT := $(abspath ..)
DEVSERVER ?= $(ROOT)/target/debug/orbivisor-devserver
OPENAPI ?= $(ROOT)/target/orbivisor-openapi.json
COMPONENTS := $(notdir $(wildcard cmd/*))
PLATFORMS ?= linux/amd64,linux/arm64
VERSION ?= dev

.PHONY: check fmt vet lint vuln test devserver openapi test-devserver images charts

check: fmt vet lint vuln test

fmt:
	@out="$$(gofmt -l .)"; if [ -n "$$out" ]; then echo "gofmt:"; echo "$$out"; exit 1; fi

vet:
	go mod verify
	go vet ./...

lint:
	go run honnef.co/go/tools/cmd/staticcheck@$(STATICCHECK_VERSION) ./...

vuln:
	go run golang.org/x/vuln/cmd/govulncheck@$(GOVULNCHECK_VERSION) ./...

test:
	go test ./...

devserver:
	cd $(ROOT) && cargo build -p orbivisord --features devserver --bin orbivisor-devserver

openapi:
	cd $(ROOT) && cargo run -q -p orbivisor-api --bin orbivisor-api-openapi > $(OPENAPI)

# Unit tests, the OpenAPI schema match and the tests against orbivisor-devserver (csi-sanity included)
test-devserver: devserver openapi
	ORBIVISOR_DEVSERVER=$(DEVSERVER) ORBIVISOR_OPENAPI=$(OPENAPI) go test -count=1 ./...

# Helm charts (helm on PATH)
charts:
	@for c in $(dir $(wildcard charts/*/Chart.yaml)); do helm lint --strict $$c || exit 1; done

# One image per command, and the CSI node plugin's (docker buildx; not pushed)
images:
	@for c in $(COMPONENTS); do \
		docker buildx build --platform $(PLATFORMS) --build-arg COMPONENT=$$c --build-arg VERSION=$(VERSION) \
			--build-arg GO_IMAGE=$(GO_IMAGE) --build-arg DISTROLESS_IMAGE=$(DISTROLESS_IMAGE) \
			-t $$c:$(VERSION) . || exit 1; \
	done
	docker buildx build --platform $(PLATFORMS) --target csi-node --build-arg COMPONENT=orbivisor-csi \
		--build-arg VERSION=$(VERSION) --build-arg GO_IMAGE=$(GO_IMAGE) --build-arg NODE_BASE_IMAGE=$(NODE_BASE_IMAGE) \
		-t orbivisor-csi-node:$(VERSION) .
