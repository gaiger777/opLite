// Command orbivisor-ccm is the Orbivisor cloud controller manager (design §9): the stock cloud node,
// node lifecycle and service controllers of k8s.io/cloud-provider with the Orbivisor provider
// (--cloud-provider=orbivisor). --cloud-config is the orbivisor-ccm Secret's config.yaml
// (`orbivisorctl k8s credentials`); --orbivisor-settings is the load balancer settings file (the
// Helm values: lbNetwork, lbFolder, externalNetwork).
package main

import (
	"os"

	"k8s.io/apimachinery/pkg/util/wait"
	"k8s.io/cloud-provider/app"
	"k8s.io/cloud-provider/app/config"
	"k8s.io/cloud-provider/names"
	"k8s.io/cloud-provider/options"
	"k8s.io/component-base/cli"
	cliflag "k8s.io/component-base/cli/flag"
	_ "k8s.io/component-base/logs/json/register"          // --logging-format=json
	_ "k8s.io/component-base/metrics/prometheus/clientgo" // client-go metrics
	_ "k8s.io/component-base/metrics/prometheus/version"  // version metric
	"k8s.io/klog/v2"

	cloudprovider "k8s.io/cloud-provider"

	"github.com/gaiger777/opLite/k8s/pkg/ccm"
)

// version is set at build time (-ldflags "-X main.version=…").
var version = "dev"

func main() {
	opts, err := options.NewCloudControllerManagerOptions()
	if err != nil {
		klog.Fatalf("orbivisor-ccm: %v", err)
	}
	var settings string
	fss := cliflag.NamedFlagSets{}
	fss.FlagSet("orbivisor").StringVar(&settings, "orbivisor-settings", "",
		"the load balancer settings file (lbNetwork, lbFolder, externalNetwork); its keys win over --cloud-config")
	initCloud := func(c *config.CompletedConfig) cloudprovider.Interface {
		shared := c.ComponentConfig.KubeCloudShared.CloudProvider
		if shared.Name != ccm.ProviderName {
			klog.Fatalf("orbivisor-ccm: --cloud-provider must be %s, not %q", ccm.ProviderName, shared.Name)
		}
		ccm.Register(version, settings)
		cloud, err := cloudprovider.InitCloudProvider(shared.Name, shared.CloudConfigFile)
		if err != nil {
			klog.Fatalf("orbivisor-ccm: %v", err)
		}
		klog.Infof("orbivisor-ccm %s: provider %s", version, ccm.ProviderName)
		return cloud
	}
	cmd := app.NewCloudControllerManagerCommand(opts, initCloud, app.DefaultInitFuncConstructors,
		names.CCMControllerAliases(), fss, wait.NeverStop)
	os.Exit(cli.Run(cmd))
}
