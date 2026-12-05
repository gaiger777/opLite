package csi

import (
	"context"
	"errors"

	"github.com/container-storage-interface/spec/lib/go/csi"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/types/known/wrapperspb"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// RequiredFeatures are the server features the controller uses (design §14.1).
var RequiredFeatures = []string{
	orbclient.FeatureDiskIDs,
	orbclient.FeatureDiskAttach,
	orbclient.FeatureVolumeSnapshots,
	orbclient.FeatureK8sIntegration,
}

// GetPluginInfo names the driver and its version.
func (d *Driver) GetPluginInfo(context.Context, *csi.GetPluginInfoRequest) (*csi.GetPluginInfoResponse, error) {
	return &csi.GetPluginInfoResponse{Name: naming.DriverName, VendorVersion: d.version}, nil
}

// GetPluginCapabilities: controller service, topology, online expansion.
func (d *Driver) GetPluginCapabilities(context.Context, *csi.GetPluginCapabilitiesRequest) (*csi.GetPluginCapabilitiesResponse, error) {
	return pluginCapabilities(), nil
}

// pluginCapabilities are the driver's — the same from the controller and the node plugin (the CO
// asks either).
func pluginCapabilities() *csi.GetPluginCapabilitiesResponse {
	service := func(t csi.PluginCapability_Service_Type) *csi.PluginCapability {
		return &csi.PluginCapability{Type: &csi.PluginCapability_Service_{Service: &csi.PluginCapability_Service{Type: t}}}
	}
	return &csi.GetPluginCapabilitiesResponse{Capabilities: []*csi.PluginCapability{
		service(csi.PluginCapability_Service_CONTROLLER_SERVICE),
		service(csi.PluginCapability_Service_VOLUME_ACCESSIBILITY_CONSTRAINTS),
		{Type: &csi.PluginCapability_VolumeExpansion_{VolumeExpansion: &csi.PluginCapability_VolumeExpansion{
			Type: csi.PluginCapability_VolumeExpansion_ONLINE,
		}}},
	}}
}

// Probe checks that the Orbivisor cluster answers this token and supports every feature the
// controller needs: an older server (or one in a rolling upgrade) is FAILED_PRECONDITION naming the
// missing features, an unreachable one UNAVAILABLE.
func (d *Driver) Probe(ctx context.Context, _ *csi.ProbeRequest) (*csi.ProbeResponse, error) {
	_, err := d.client.RequireFeatures(ctx, RequiredFeatures...)
	var missing *orbclient.MissingFeaturesError
	if errors.As(err, &missing) {
		return nil, status.Error(codes.FailedPrecondition, err.Error())
	}
	if err != nil {
		return nil, Status(err)
	}
	return &csi.ProbeResponse{Ready: wrapperspb.Bool(true)}, nil
}
