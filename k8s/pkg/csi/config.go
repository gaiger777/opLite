// Package csi is the Orbivisor CSI driver csi.orbivisor.io (design §8): the identity and controller
// services that turn PVCs into Orbivisor volumes (create, delete, attach to the node VM, expand,
// snapshot, clone, list) through one cluster's fenced token. The node service (88-7) has no Orbivisor
// credentials.
package csi

import (
	"errors"
	"fmt"
	"os"
	"sort"
	"strings"

	"go.yaml.in/yaml/v3"

	"github.com/gaiger777/opLite/k8s/internal/naming"
)

// Config is the `config.yaml` of the orbivisor-csi Secret (`orbivisorctl k8s credentials`).
type Config struct {
	// URL is the Orbivisor API base (https://node:8006).
	URL string `yaml:"url"`
	// Token is the cluster's CSI token (scoped, fenced k8s.orbivisor.io/cluster=<Cluster>).
	Token string `yaml:"token"`
	// CAFingerprint pins the cluster CA (sha256:<hex>).
	CAFingerprint string `yaml:"ca_fingerprint"`
	// CAPEM is the cluster CA itself (optional; the fingerprint is enough).
	CAPEM string `yaml:"ca_pem"`
	// Cluster is the Kubernetes cluster name — the fence label value every volume gets.
	Cluster string `yaml:"cluster"`
	// Region is the Orbivisor cluster name (topology region). Empty: read from the server.
	Region string `yaml:"region"`
}

// LoadConfig reads and checks a config file.
func LoadConfig(path string) (*Config, error) {
	raw, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	var c Config
	if err := yaml.Unmarshal(raw, &c); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	if err := c.Check(); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	return &c, nil
}

// Check reports a missing url, token or cluster.
func (c *Config) Check() error {
	var missing []string
	for name, v := range map[string]string{"url": c.URL, "token": c.Token, "cluster": c.Cluster} {
		if strings.TrimSpace(v) == "" {
			missing = append(missing, name)
		}
	}
	if len(missing) > 0 {
		sort.Strings(missing)
		return errors.New("missing " + strings.Join(missing, ", "))
	}
	return nil
}

// StorageClass parameters (design §8.3).
const (
	ParamPool   = "pool"
	ParamFSType = "fsType"
	ParamFormat = "format"
	ParamBus    = "bus"
	// paramPrefix marks the provisioner's --extra-create-metadata parameters.
	paramPrefix = "csi.storage.k8s.io/"
	paramPVC    = paramPrefix + "pvc/name"
	paramPVCNS  = paramPrefix + "pvc/namespace"
	paramPV     = paramPrefix + "pv/name"
)

// Buses a volume is attached on.
const (
	BusSCSI       = "scsi"
	BusVirtioBlk  = "virtio-blk"
	contextBus    = "bus"
	contextFSType = "fsType"
)

// params are the checked StorageClass parameters of a CreateVolume.
type params struct {
	pool   string
	fsType string
	format string
	bus    string
	// labels from the extra create metadata (PVC, PV)
	labels map[string]string
}

// parseParams checks the parameters: pool is required, fsType ext4|xfs, format qcow2|raw, bus
// scsi|virtio-blk; other keys than csi.storage.k8s.io/* are refused.
func parseParams(in map[string]string) (*params, error) {
	p := &params{bus: BusSCSI, labels: map[string]string{}}
	for k, v := range in {
		switch k {
		case ParamPool:
			p.pool = v
		case ParamFSType:
			if v != "" && v != "ext4" && v != "xfs" {
				return nil, fmt.Errorf("parameter fsType %q: use ext4 or xfs", v)
			}
			p.fsType = v
		case ParamFormat:
			if v != "" && v != "qcow2" && v != "raw" {
				return nil, fmt.Errorf("parameter format %q: use qcow2 or raw", v)
			}
			p.format = v
		case ParamBus:
			if v != BusSCSI && v != BusVirtioBlk {
				return nil, fmt.Errorf("parameter bus %q: use scsi or virtio-blk", v)
			}
			p.bus = v
		default:
			if !strings.HasPrefix(k, paramPrefix) {
				return nil, fmt.Errorf("unknown parameter %q (pool, fsType, format, bus)", k)
			}
		}
	}
	if p.pool == "" {
		return nil, errors.New("parameter pool is required")
	}
	if pv := in[paramPV]; pv != "" {
		p.labels[naming.PVLabel] = pv
	}
	if pvc := in[paramPVC]; pvc != "" {
		p.labels[naming.PVCLabel] = in[paramPVCNS] + "/" + pvc
	}
	return p, nil
}
