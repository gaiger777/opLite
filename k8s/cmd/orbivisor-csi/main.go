// Command orbivisor-csi is the Orbivisor CSI driver (csi.orbivisor.io). --mode=controller serves the
// identity and controller services next to the CSI sidecars (provisioner, attacher, resizer,
// snapshotter) with the cluster's fenced token from the orbivisor-csi Secret. --mode=node serves the
// identity and node services on every node VM (the DaemonSet, privileged): it holds no Orbivisor
// credentials and reads no config file — its settings are flags.
package main

import (
	"context"
	"flag"
	"fmt"
	"log/slog"
	"os"
	"os/signal"
	"runtime"
	"strings"
	"syscall"

	"github.com/gaiger777/opLite/k8s/pkg/csi"
)

// version is set at build time (-ldflags "-X main.version=…").
var version = "dev"

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, "orbivisor-csi:", err)
		os.Exit(1)
	}
}

func run() error {
	mode := flag.String("mode", "controller", "controller (identity + controller services) or node (identity + node services)")
	endpoint := flag.String("endpoint", "unix:///csi/csi.sock", "CSI endpoint (unix:///path or tcp://host:port)")
	config := flag.String("config", "/etc/orbivisor-csi/config.yaml", "controller: config file (the orbivisor-csi Secret's config.yaml)")
	region := flag.String("region", "", "node: topology region — the Orbivisor cluster name (the controller's region)")
	maxVolumes := flag.Int64("max-volumes-per-node", csi.DefaultMaxVolumesPerNode, "node: volumes one node VM takes")
	hostTopologyFile := flag.String("host-topology-file", "",
		"node: file holding the Orbivisor node id this VM is pinned to (node-local pools; empty: region only)")
	debug := flag.Bool("debug", false, "log every call")
	showVersion := flag.Bool("version", false, "print the version and exit")
	flag.Parse()
	if *showVersion {
		fmt.Println(version)
		return nil
	}
	level := slog.LevelInfo
	if *debug {
		level = slog.LevelDebug
	}
	log := slog.New(slog.NewTextHandler(os.Stderr, &slog.HandlerOptions{Level: level}))
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	switch *mode {
	case "controller":
		cfg, err := csi.LoadConfig(*config)
		if err != nil {
			return err
		}
		d, err := csi.NewDriver(ctx, *cfg, version, log)
		if err != nil {
			return err
		}
		s := csi.NewServer(log)
		d.Register(s)
		log.Info("serving the CSI controller", "endpoint", *endpoint, "cluster", cfg.Cluster, "region", d.Region(), "version", version)
		return csi.Serve(ctx, s, *endpoint)
	case "node":
		if runtime.GOOS != "linux" {
			return fmt.Errorf("--mode=node runs on Linux node VMs")
		}
		cfg := csi.NodeConfig{Region: *region, MaxVolumesPerNode: *maxVolumes}
		if *hostTopologyFile != "" {
			raw, err := os.ReadFile(*hostTopologyFile)
			if err != nil {
				return err
			}
			if cfg.HostTopology = strings.TrimSpace(string(raw)); cfg.HostTopology == "" {
				return fmt.Errorf("%s is empty (the Orbivisor node id)", *hostTopologyFile)
			}
		}
		n, err := csi.NewNode(cfg, version, csi.NewSysDevices(), csi.SysDMI{Path: csi.DMIProductUUID}, csi.NewMounter())
		if err != nil {
			return err
		}
		s := csi.NewServer(log)
		n.Register(s)
		log.Info("serving the CSI node", "endpoint", *endpoint, "region", cfg.Region, "host", cfg.HostTopology, "version", version)
		return csi.Serve(ctx, s, *endpoint)
	}
	return fmt.Errorf("--mode %q: use controller or node", *mode)
}
