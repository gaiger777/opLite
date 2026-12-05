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

.PHONY: check fmt vet lint vuln test devserver openapi test-devserver images charts generate release-manifests envtest

check: fmt vet lint vuln test

fmt:
	@out="$$(gofmt -l .)"; if [ -n "$$out" ]; then echo "gofmt:"; echo "$$out"; exit 1; fi

vet:
	go mod verify
	go vet ./...
	go vet -tags e2e ./test/...

lint:
	go run honnef.co/go/tools/cmd/staticcheck@$(STATICCHECK_VERSION) -tags e2e ./...

vuln:
	go run golang.org/x/vuln/cmd/govulncheck@$(GOVULNCHECK_VERSION) ./...

test:
	go test ./...

devserver:
	cd $(ROOT) && cargo build -p orbivisord --features devserver --bin orbivisor-devserver

openapi:
	cd $(ROOT) && cargo run -q -p orbivisor-api --bin orbivisor-api-openapi > $(OPENAPI)

# Unit tests, the OpenAPI schema match and the tests against orbivisor-devserver (csi-sanity included;
# the Cluster API provider's with envtest)
test-devserver: devserver openapi
	KUBEBUILDER_ASSETS="$$($(MAKE) -s envtest)" ORBIVISOR_DEVSERVER=$(DEVSERVER) ORBIVISOR_OPENAPI=$(OPENAPI) go test -count=1 ./...

# Cluster API provider (88-9): deepcopy, CRDs, RBAC and webhook manifests from the markers, then the
# clusterctl components (templates/infrastructure-components.yaml — TestInfrastructureComponents checks it)
generate:
	go run sigs.k8s.io/controller-tools/cmd/controller-gen@$(CONTROLLER_GEN_VERSION) object paths=./api/...
	go run sigs.k8s.io/controller-tools/cmd/controller-gen@$(CONTROLLER_GEN_VERSION) crd rbac:roleName=manager-role webhook \
		paths=./api/... paths=./internal/controller/... output:crd:artifacts:config=config/crd/bases \
		output:rbac:artifacts:config=config/rbac output:webhook:artifacts:config=config/webhook
	$(MAKE) release-manifests

release-manifests:
	go run sigs.k8s.io/kustomize/kustomize/v5@$(KUSTOMIZE_VERSION) build config/default > templates/infrastructure-components.yaml

# kube-apiserver and etcd for the provider's envtest (KUBEBUILDER_ASSETS=$$(make -s envtest))
envtest:
	@go run sigs.k8s.io/controller-runtime/tools/setup-envtest@$(SETUP_ENVTEST_VERSION) use -p path $(ENVTEST_K8S_VERSION)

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
