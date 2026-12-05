// Command orbivisor-csi is the Orbivisor CSI driver (csi.orbivisor.io). --mode=controller serves the
// identity and controller services next to the CSI sidecars (provisioner, attacher, resizer,
// snapshotter) with the cluster's fenced token from the orbivisor-csi Secret. --mode=node (the
// DaemonSet without Orbivisor credentials) is not built yet.
package main

import (
	"context"
	"flag"
	"fmt"
	"log/slog"
	"os"
	"os/signal"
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
	mode := flag.String("mode", "controller", "controller (identity + controller services)")
	endpoint := flag.String("endpoint", "unix:///csi/csi.sock", "CSI endpoint (unix:///path or tcp://host:port)")
	config := flag.String("config", "/etc/orbivisor-csi/config.yaml", "config file (the orbivisor-csi Secret's config.yaml)")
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
		return fmt.Errorf("--mode=node is not available in this build yet")
	}
	return fmt.Errorf("--mode %q: use controller or node", *mode)
}
