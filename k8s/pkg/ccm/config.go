// Package ccm is the Orbivisor cloud provider of the cloud controller manager orbivisor-ccm (design
// §9): InstancesV2 ties Kubernetes nodes to their Orbivisor VMs (provider ID, instance type,
// addresses, zone, region) and LoadBalancer turns `type: LoadBalancer` Services into Orbivisor load
// balancers, through one cluster's fenced token.
package ccm

import (
	"errors"
	"fmt"
	"io"
	"os"
	"sort"
	"strings"

	"go.yaml.in/yaml/v3"
)

// Config is the CCM's configuration: the `config.yaml` of the orbivisor-ccm Secret
// (`orbivisorctl k8s credentials` — url, token, ca_fingerprint, cluster, region) and the load
// balancer settings of the Helm values (lbNetwork, lbFolder, externalNetwork).
type Config struct {
	// URL is the Orbivisor API base (https://node:8006).
	URL string `yaml:"url"`
	// Token is the cluster's CCM token (scoped, fenced k8s.orbivisor.io/cluster=<Cluster>).
	Token string `yaml:"token"`
	// CAFingerprint pins the cluster CA (sha256:<hex>).
	CAFingerprint string `yaml:"ca_fingerprint"`
	// CAPEM is the cluster CA itself (optional; the fingerprint is enough).
	CAPEM string `yaml:"ca_pem"`
	// Cluster is the Kubernetes cluster name: the label value of its VMs and load balancers.
	Cluster string `yaml:"cluster"`
	// Region is the Orbivisor cluster name (topology region). Empty: read from the server.
	Region string `yaml:"region"`

	// LBNetwork is the SDN overlay network of the load balancer VIPs; every node VM needs a NIC on
	// it (the members). Empty turns the load balancer off.
	LBNetwork string `yaml:"lbNetwork"`
	// LBFolder is the network folder the load balancers go to ("/k8s", "workspace:/team/k8s" or an
	// id) — where the token has network.config. Empty: the network tree's root.
	LBFolder string `yaml:"lbFolder"`
	// ExternalNetwork is the default provider network of the external VIP (annotation
	// lb.orbivisor.io/external-network overrides it). Empty: VIPs are internal only.
	ExternalNetwork string `yaml:"externalNetwork"`
}

// readConfig reads the cloud config (the Secret's config.yaml) and then the settings file (the Helm
// values' load balancer settings; "" = none), whose keys win, and checks the result.
func readConfig(cloudConfig io.Reader, settings string) (*Config, error) {
	var c Config
	raw, err := io.ReadAll(cloudConfig)
	if err != nil {
		return nil, err
	}
	if err := yaml.Unmarshal(raw, &c); err != nil {
		return nil, fmt.Errorf("--cloud-config: %w", err)
	}
	if settings != "" {
		raw, err := os.ReadFile(settings)
		if err != nil {
			return nil, err
		}
		if err := yaml.Unmarshal(raw, &c); err != nil {
			return nil, fmt.Errorf("%s: %w", settings, err)
		}
	}
	if err := c.Check(); err != nil {
		return nil, fmt.Errorf("--cloud-config: %w", err)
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
