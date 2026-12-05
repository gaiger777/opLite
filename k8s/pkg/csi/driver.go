package csi

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"net"
	"net/url"
	"os"
	"strings"
	"time"

	"github.com/container-storage-interface/spec/lib/go/csi"
	"google.golang.org/grpc"

	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// Driver serves the identity and controller services with one Orbivisor client.
type Driver struct {
	csi.UnimplementedIdentityServer
	csi.UnimplementedControllerServer

	cfg     Config
	client  *orbclient.Client
	region  string
	version string
	log     *slog.Logger
}

// NewDriver makes the controller-side driver. The region is the config's, else the Orbivisor
// cluster name read now (an unreachable server is an error then).
func NewDriver(ctx context.Context, cfg Config, version string, log *slog.Logger) (*Driver, error) {
	if err := cfg.Check(); err != nil {
		return nil, err
	}
	client, err := orbclient.New(orbclient.Config{
		URL: cfg.URL, Token: cfg.Token, CAFingerprint: cfg.CAFingerprint, CAPEM: cfg.CAPEM,
		Component: "csi", Version: version,
	})
	if err != nil {
		return nil, err
	}
	if log == nil {
		log = slog.Default()
	}
	d := &Driver{cfg: cfg, client: client, region: cfg.Region, version: version, log: log}
	if d.region == "" {
		f, err := client.Features(ctx)
		if err != nil {
			return nil, fmt.Errorf("reading the Orbivisor cluster name (region): %w", err)
		}
		d.region = f.Name
	}
	if _, err := client.RequireFeatures(ctx, RequiredFeatures...); err != nil {
		// Not fatal: Probe and every RPC report it until the cluster is upgraded.
		log.Warn("the Orbivisor cluster is not ready for the CSI driver", "error", err)
	}
	return d, nil
}

// Client is the driver's Orbivisor client (tests set its poll interval).
func (d *Driver) Client() *orbclient.Client { return d.client }

// Region is the topology region.
func (d *Driver) Region() string { return d.region }

// Register adds the identity and controller services to a gRPC server.
func (d *Driver) Register(s *grpc.Server) {
	csi.RegisterIdentityServer(s, d)
	csi.RegisterControllerServer(s, d)
}

// NewServer is a gRPC server that logs each call and turns errors into gRPC codes (Status).
func NewServer(log *slog.Logger) *grpc.Server {
	return grpc.NewServer(grpc.UnaryInterceptor(func(ctx context.Context, req any, info *grpc.UnaryServerInfo,
		handler grpc.UnaryHandler) (any, error) {
		start := time.Now()
		resp, err := handler(ctx, req)
		err = Status(err)
		if err != nil {
			log.Warn("csi call failed", "method", info.FullMethod, "error", err, "duration", time.Since(start))
		} else {
			log.Debug("csi call", "method", info.FullMethod, "duration", time.Since(start))
		}
		return resp, err
	}))
}

// Listen opens a CSI endpoint: unix:///path/csi.sock (an old socket file is removed) or
// tcp://host:port.
func Listen(endpoint string) (net.Listener, error) {
	u, err := url.Parse(endpoint)
	if err != nil {
		return nil, fmt.Errorf("endpoint %q: %w", endpoint, err)
	}
	switch u.Scheme {
	case "unix":
		path := u.Path
		if path == "" {
			path = u.Opaque
		}
		if path == "" {
			return nil, fmt.Errorf("endpoint %q has no socket path", endpoint)
		}
		if err := os.Remove(path); err != nil && !errors.Is(err, os.ErrNotExist) {
			return nil, err
		}
		return net.Listen("unix", path)
	case "tcp":
		return net.Listen("tcp", u.Host)
	}
	return nil, fmt.Errorf("endpoint %q: use unix:///path or tcp://host:port", endpoint)
}

// Serve serves s on endpoint until ctx ends.
func Serve(ctx context.Context, s *grpc.Server, endpoint string) error {
	l, err := Listen(endpoint)
	if err != nil {
		return err
	}
	return ServeListener(ctx, s, l)
}

// ServeListener serves s on l until ctx ends.
func ServeListener(ctx context.Context, s *grpc.Server, l net.Listener) error {
	go func() {
		<-ctx.Done()
		s.GracefulStop()
	}()
	err := s.Serve(l)
	if errors.Is(err, grpc.ErrServerStopped) || (err != nil && strings.Contains(err.Error(), "use of closed network connection")) {
		return nil
	}
	return err
}
