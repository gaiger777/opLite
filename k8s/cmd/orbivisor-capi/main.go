// Command orbivisor-capi is the Orbivisor Cluster API infrastructure provider (infrastructure-orbivisor,
// design §10): a controller-runtime manager (container `manager` in infrastructure-components.yaml)
// with the OrbivisorCluster and OrbivisorMachine reconcilers and the webhooks of the four kinds. The
// Orbivisor credentials come from each cluster's Secret (credentialsRef), not from the manager.
package main

import (
	"context"
	"flag"
	"fmt"
	"os"
	"time"

	"k8s.io/apimachinery/pkg/runtime"
	clientgoscheme "k8s.io/client-go/kubernetes/scheme"
	clusterv1 "sigs.k8s.io/cluster-api/api/core/v1beta2"
	ipamv1 "sigs.k8s.io/cluster-api/api/ipam/v1beta2"
	ctrl "sigs.k8s.io/controller-runtime"
	"sigs.k8s.io/controller-runtime/pkg/cache"
	"sigs.k8s.io/controller-runtime/pkg/config"
	"sigs.k8s.io/controller-runtime/pkg/healthz"
	"sigs.k8s.io/controller-runtime/pkg/log/zap"
	metricsserver "sigs.k8s.io/controller-runtime/pkg/metrics/server"
	"sigs.k8s.io/controller-runtime/pkg/webhook"

	infrav1 "github.com/gaiger777/opLite/k8s/api/v1alpha1"
	ctrlr "github.com/gaiger777/opLite/k8s/internal/controller"
)

// version is set at build time (-ldflags "-X main.version=…").
var version = "dev"

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, "orbivisor-capi:", err)
		os.Exit(1)
	}
}

// Scheme holds the kinds the provider reads and writes.
func Scheme() *runtime.Scheme {
	s := runtime.NewScheme()
	for _, add := range []func(*runtime.Scheme) error{
		clientgoscheme.AddToScheme, clusterv1.AddToScheme, ipamv1.AddToScheme, infrav1.AddToScheme,
	} {
		if err := add(s); err != nil {
			panic(err)
		}
	}
	return s
}

func run() error {
	var (
		namespace    = flag.String("namespace", "", "watch only this namespace (default: all)")
		watchFilter  = flag.String("watch-filter", "", "reconcile only objects with the label cluster.x-k8s.io/watch-filter=<value>")
		metricsAddr  = flag.String("metrics-bind-address", ":8080", "metrics address (0 turns it off)")
		probeAddr    = flag.String("health-probe-bind-address", ":9440", "health probe address")
		webhookPort  = flag.Int("webhook-port", 9443, "webhook server port (0 turns the webhooks off)")
		webhookCerts = flag.String("webhook-cert-dir", "/tmp/k8s-webhook-server/serving-certs", "webhook TLS certificate directory")
		leaderElect  = flag.Bool("leader-elect", true, "use leader election (one active manager)")
		concurrency  = flag.Int("concurrency", 10, "machines and clusters reconciled at once")
		syncPeriod   = flag.Duration("sync-period", 10*time.Minute, "full resync interval")
		showVersion  = flag.Bool("version", false, "print the version and exit")
		zapOptions   = zap.Options{}
	)
	zapOptions.BindFlags(flag.CommandLine)
	flag.Parse()
	if *showVersion {
		fmt.Println(version)
		return nil
	}
	ctrl.SetLogger(zap.New(zap.UseFlagOptions(&zapOptions)))
	opts := ctrl.Options{
		Scheme:                 Scheme(),
		Metrics:                metricsserver.Options{BindAddress: *metricsAddr},
		HealthProbeBindAddress: *probeAddr,
		LeaderElection:         *leaderElect,
		LeaderElectionID:       "orbivisor-capi-leader.infrastructure.cluster.x-k8s.io",
		Cache:                  cache.Options{SyncPeriod: syncPeriod},
		Controller:             config.Controller{MaxConcurrentReconciles: *concurrency},
	}
	if *namespace != "" {
		opts.Cache.DefaultNamespaces = map[string]cache.Config{*namespace: {}}
	}
	if *webhookPort != 0 {
		opts.WebhookServer = webhook.NewServer(webhook.Options{Port: *webhookPort, CertDir: *webhookCerts})
	}
	mgr, err := ctrl.NewManager(ctrl.GetConfigOrDie(), opts)
	if err != nil {
		return err
	}
	ctx := ctrl.SetupSignalHandler()
	if err := Setup(ctx, mgr, *watchFilter); err != nil {
		return err
	}
	if *webhookPort != 0 {
		if err := infrav1.SetupWebhooks(mgr); err != nil {
			return err
		}
	}
	if err := mgr.AddHealthzCheck("healthz", healthz.Ping); err != nil {
		return err
	}
	if err := mgr.AddReadyzCheck("readyz", healthz.Ping); err != nil {
		return err
	}
	ctrl.Log.Info("starting", "version", version)
	return mgr.Start(ctx)
}

// Setup registers the two reconcilers.
func Setup(ctx context.Context, mgr ctrl.Manager, watchFilter string) error {
	o := &ctrlr.Orbivisor{Version: version}
	if err := (&ctrlr.ClusterReconciler{Client: mgr.GetClient(), Orbivisor: o, WatchFilter: watchFilter}).SetupWithManager(ctx, mgr); err != nil {
		return err
	}
	return (&ctrlr.MachineReconciler{Client: mgr.GetClient(), Orbivisor: o, WatchFilter: watchFilter}).SetupWithManager(ctx, mgr)
}
