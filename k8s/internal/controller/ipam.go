package controller

import (
	"context"
	"fmt"
	"net"
	"strconv"

	apierrors "k8s.io/apimachinery/pkg/api/errors"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	clusterv1 "sigs.k8s.io/cluster-api/api/core/v1beta2"
	ipamv1 "sigs.k8s.io/cluster-api/api/ipam/v1beta2"
	"sigs.k8s.io/controller-runtime/pkg/client"
	"sigs.k8s.io/controller-runtime/pkg/controller/controllerutil"

	infrav1 "github.com/gaiger777/opLite/k8s/api/v1alpha1"
)

// claimName is the IPAddressClaim of NIC i of a machine.
func claimName(machine string, i int) string { return machine + "-" + strconv.Itoa(i) }

// staticNetworks claims an address for every NIC with an ipPoolRef (Cluster API IPAM, design §10.4) and
// returns the cloud-init networks: the claimed address for those NICs, DHCP ({}) for the others. nil
// without any ipPoolRef (the template's cloud-init networks stay). ready is false while a claim has no
// address yet.
func staticNetworks(ctx context.Context, kube client.Client, om *infrav1.OrbivisorMachine, clusterName string) (nets []cloudInitNet, ready bool, err error) {
	if om.Spec.Network == nil {
		return nil, true, nil
	}
	claims := false
	for _, d := range om.Spec.Network.Devices {
		claims = claims || d.IPPoolRef != nil
	}
	if !claims {
		return nil, true, nil
	}
	ready = true
	for i, d := range om.Spec.Network.Devices {
		if d.IPPoolRef == nil {
			nets = append(nets, cloudInitNet{})
			continue
		}
		addr, err := claim(ctx, kube, om, i, *d.IPPoolRef, clusterName)
		if err != nil {
			return nil, false, err
		}
		if addr == nil {
			ready = false
			continue
		}
		cfg, err := staticConfig(addr)
		if err != nil {
			return nil, false, err
		}
		nets = append(nets, cfg)
	}
	return nets, ready, nil
}

// claim makes (once) the IPAddressClaim of NIC i, owned by the machine, and returns its IPAddress
// (nil while the IPAM provider has not answered).
func claim(ctx context.Context, kube client.Client, om *infrav1.OrbivisorMachine, i int, pool ipamv1.IPPoolReference, clusterName string) (*ipamv1.IPAddress, error) {
	c := &ipamv1.IPAddressClaim{}
	key := client.ObjectKey{Namespace: om.Namespace, Name: claimName(om.Name, i)}
	err := kube.Get(ctx, key, c)
	if apierrors.IsNotFound(err) {
		c = &ipamv1.IPAddressClaim{
			ObjectMeta: metav1.ObjectMeta{
				Namespace: key.Namespace, Name: key.Name,
				Labels: map[string]string{clusterv1.ClusterNameLabel: clusterName},
			},
			Spec: ipamv1.IPAddressClaimSpec{ClusterName: clusterName, PoolRef: pool},
		}
		if err := controllerutil.SetControllerReference(om, c, kube.Scheme()); err != nil {
			return nil, err
		}
		if err := kube.Create(ctx, c); err != nil {
			return nil, err
		}
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if c.Status.AddressRef.Name == "" {
		return nil, nil
	}
	addr := &ipamv1.IPAddress{}
	if err := kube.Get(ctx, client.ObjectKey{Namespace: om.Namespace, Name: c.Status.AddressRef.Name}, addr); err != nil {
		if apierrors.IsNotFound(err) {
			return nil, nil
		}
		return nil, err
	}
	return addr, nil
}

// staticConfig is the cloud-init setting of an IPAddress.
func staticConfig(a *ipamv1.IPAddress) (cloudInitNet, error) {
	ip := net.ParseIP(a.Spec.Address)
	if ip == nil || a.Spec.Prefix == nil {
		return cloudInitNet{}, fmt.Errorf("IPAddress %s: %q/%v is not an address with a prefix", a.Name, a.Spec.Address, a.Spec.Prefix)
	}
	cfg := &ipConfig{Mode: "static", Address: fmt.Sprintf("%s/%d", ip, *a.Spec.Prefix), Gateway: a.Spec.Gateway}
	if ip.To4() != nil {
		return cloudInitNet{IPv4: cfg}, nil
	}
	return cloudInitNet{IPv6: cfg}, nil
}

// releaseClaims deletes the machine's IPAddressClaims (they are owned too; this frees the addresses
// before the machine object goes).
func releaseClaims(ctx context.Context, kube client.Client, om *infrav1.OrbivisorMachine) error {
	if om.Spec.Network == nil {
		return nil
	}
	for i, d := range om.Spec.Network.Devices {
		if d.IPPoolRef == nil {
			continue
		}
		c := &ipamv1.IPAddressClaim{ObjectMeta: metav1.ObjectMeta{Namespace: om.Namespace, Name: claimName(om.Name, i)}}
		if err := kube.Delete(ctx, c); err != nil && !apierrors.IsNotFound(err) {
			return err
		}
	}
	return nil
}
