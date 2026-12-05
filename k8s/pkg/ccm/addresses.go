package ccm

import (
	"context"
	"net/netip"
	"strings"
	"sync"
	"time"

	v1 "k8s.io/api/core/v1"

	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// GuestCacheTTL is how long a VM's guest agent answer is reused (design §9.1).
const GuestCacheTTL = 30 * time.Second

// nodeAddresses are a node VM's addresses (design §9.1): InternalIP = the SDN addresses of its NICs;
// a VM without any (bridge networks) takes the guest agent's addresses of its own NICs (matched by
// MAC — not the CNI bridges and tunnels inside the guest); ExternalIP = the floating IPs on its NICs;
// Hostname = the VM name.
func nodeAddresses(vm *orbclient.Instance, guest *orbclient.GuestInfo, fips []orbclient.FloatingIP) []v1.NodeAddress {
	var out []v1.NodeAddress
	seen := map[string]bool{}
	add := func(t v1.NodeAddressType, ip string) {
		a, err := netip.ParseAddr(ip)
		if err != nil {
			return
		}
		ip = a.Unmap().String()
		if seen[string(t)+ip] {
			return
		}
		seen[string(t)+ip] = true
		out = append(out, v1.NodeAddress{Type: t, Address: ip})
	}
	macs := map[string]bool{}
	for _, n := range vm.Spec.NICs {
		macs[strings.ToLower(n.MAC)] = true
		for _, ip := range n.IPs {
			add(v1.NodeInternalIP, ip)
		}
	}
	if len(out) == 0 && guest != nil && guest.State == orbclient.GuestAnswered && guest.Info != nil {
		for _, nic := range guest.Info.Interfaces {
			if !macs[strings.ToLower(nic.MAC)] {
				continue
			}
			for _, a := range nic.Addresses {
				ip, err := netip.ParseAddr(a.IP)
				if err != nil || ip.IsLoopback() || ip.IsLinkLocalUnicast() || ip.IsUnspecified() || ip.IsMulticast() {
					continue
				}
				add(v1.NodeInternalIP, a.IP)
			}
		}
	}
	for _, f := range fips {
		if f.Spec.Target != nil && f.Spec.Target.VM == vm.ID && f.Spec.Address != "" {
			add(v1.NodeExternalIP, f.Spec.Address)
		}
	}
	out = append(out, v1.NodeAddress{Type: v1.NodeHostName, Address: vm.Name})
	return out
}

// hasSDNAddresses reports whether a VM's NICs have SDN addresses (no guest agent question needed).
func hasSDNAddresses(vm *orbclient.Instance) bool {
	for _, n := range vm.Spec.NICs {
		if len(n.IPs) > 0 {
			return true
		}
	}
	return false
}

// guestCache keeps each VM's guest agent answer for GuestCacheTTL.
type guestCache struct {
	mu      sync.Mutex
	now     func() time.Time
	entries map[string]guestEntry
	read    func(ctx context.Context, vm string) (*orbclient.GuestInfo, error)
}

type guestEntry struct {
	at   time.Time
	info *orbclient.GuestInfo
}

func newGuestCache(read func(ctx context.Context, vm string) (*orbclient.GuestInfo, error)) *guestCache {
	return &guestCache{now: time.Now, entries: map[string]guestEntry{}, read: read}
}

// get is the VM's guest agent answer, asked again after GuestCacheTTL. A failed question is not
// cached (the node may come back).
func (g *guestCache) get(ctx context.Context, vm string) (*orbclient.GuestInfo, error) {
	g.mu.Lock()
	e, ok := g.entries[vm]
	g.mu.Unlock()
	if ok && g.now().Sub(e.at) < GuestCacheTTL {
		return e.info, nil
	}
	info, err := g.read(ctx, vm)
	if err != nil {
		return nil, err
	}
	g.mu.Lock()
	defer g.mu.Unlock()
	now := g.now()
	for id, old := range g.entries {
		if now.Sub(old.at) >= GuestCacheTTL {
			delete(g.entries, id)
		}
	}
	g.entries[vm] = guestEntry{at: now, info: info}
	return info, nil
}
