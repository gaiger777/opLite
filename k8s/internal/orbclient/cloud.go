package orbclient

import (
	"context"
	"fmt"
	"net/http"
	"strings"
)

// The endpoints the cloud controller manager uses (plan 88-8): VMs with their NICs, nodes (zone),
// floating IPs (ExternalIP), the guest agent (addresses of NICs without SDN addresses), load
// balancers and folders (where load balancers live).

// VM phases the components act on.
const (
	PhaseRunning = "running"
	PhaseStopped = "stopped"
	PhaseFailed  = "failed"
)

// NIC is one VM NIC (NicSpec).
type NIC struct {
	Network string `json:"network"`
	MAC     string `json:"mac,omitempty"`
	// IPs are the SDN addresses the server gave (empty on bridge networks).
	IPs []string `json:"ips,omitempty"`
}

// CPU is a VM's CPU shape.
type CPU struct {
	Sockets int `json:"sockets"`
	Cores   int `json:"cores"`
}

// VCPUs is sockets × cores.
func (c CPU) VCPUs() int {
	s := c.Sockets
	if s == 0 {
		s = 1
	}
	return s * c.Cores
}

// InstanceSpec is the part of a VM spec the CCM reads.
type InstanceSpec struct {
	CPU       CPU    `json:"cpu"`
	MemoryMiB uint64 `json:"memory_mib"`
	NICs      []NIC  `json:"nics,omitempty"`
}

// InstanceStatus is the part of a VM status the CCM reads.
type InstanceStatus struct {
	Phase string `json:"phase"`
	// Node is the id of the node the VM runs on.
	Node *string `json:"node,omitempty"`
}

// Instance is a VM as the CCM reads it (shape and NICs).
type Instance struct {
	ID     string            `json:"id"`
	Name   string            `json:"name"`
	Labels map[string]string `json:"labels,omitempty"`
	Spec   InstanceSpec      `json:"spec"`
	Status InstanceStatus    `json:"status"`
}

// Instance reads one VM (id or name) with its NICs.
func (c *Client) Instance(ctx context.Context, key string) (*Instance, error) {
	var v Instance
	if err := c.Get(ctx, "/vms/"+seg(key), nil, &v); err != nil {
		return nil, err
	}
	return &v, nil
}

// Instances lists the VMs with all these labels, with their NICs.
func (c *Client) Instances(ctx context.Context, labels map[string]string) ([]Instance, error) {
	var l list[Instance]
	if err := c.Get(ctx, "/vms", LabelQuery(labels), &l); err != nil {
		return nil, err
	}
	return l.Items, nil
}

// Node is an Orbivisor node (its labels carry the zone).
type Node struct {
	ID     string            `json:"id"`
	Name   string            `json:"name"`
	Labels map[string]string `json:"labels,omitempty"`
}

// Nodes lists the Orbivisor nodes (cluster.read at the root).
func (c *Client) Nodes(ctx context.Context) ([]Node, error) {
	var l list[Node]
	if err := c.Get(ctx, "/nodes", nil, &l); err != nil {
		return nil, err
	}
	return l.Items, nil
}

// NICRef is a VM NIC by MAC (a floating IP's or load balancer member's target).
type NICRef struct {
	VM  string `json:"vm"`
	MAC string `json:"mac"`
}

// FloatingIP is a floating IP.
type FloatingIP struct {
	ID   string `json:"id"`
	Name string `json:"name"`
	Spec struct {
		Network string  `json:"network"`
		Address string  `json:"address,omitempty"`
		Target  *NICRef `json:"target,omitempty"`
	} `json:"spec"`
}

// FloatingIPs lists the floating IPs this token reads.
func (c *Client) FloatingIPs(ctx context.Context) ([]FloatingIP, error) {
	var l list[FloatingIP]
	if err := c.Get(ctx, "/floating-ips", nil, &l); err != nil {
		return nil, err
	}
	return l.Items, nil
}

// Guest agent answer states.
const GuestAnswered = "answered"

// GuestAddress is one address of a guest NIC.
type GuestAddress struct {
	IP     string `json:"ip"`
	Prefix int    `json:"prefix"`
}

// GuestNIC is one NIC the guest agent reports.
type GuestNIC struct {
	Name      string         `json:"name"`
	MAC       string         `json:"mac,omitempty"`
	Addresses []GuestAddress `json:"addresses,omitempty"`
}

// GuestDetails is what the guest agent reported (the part the CCM reads).
type GuestDetails struct {
	Interfaces []GuestNIC `json:"interfaces,omitempty"`
}

// GuestInfo is GET /vms/{key}/guest: Info is there when State is answered.
type GuestInfo struct {
	State string        `json:"state"`
	Info  *GuestDetails `json:"info,omitempty"`
}

// Guest reads what the guest agent reported last (the node's cache, refreshed every minute).
func (c *Client) Guest(ctx context.Context, vm string) (*GuestInfo, error) {
	var g GuestInfo
	if err := c.Get(ctx, "/vms/"+seg(vm)+"/guest", nil, &g); err != nil {
		return nil, err
	}
	return &g, nil
}

// Load balancer protocols.
const (
	ProtocolTCP = "tcp"
	ProtocolUDP = "udp"
)

// LBMember is a load balancer member: a VM NIC (VM, MAC) or an address (IP), and its port.
type LBMember struct {
	VM   string `json:"vm,omitempty"`
	MAC  string `json:"mac,omitempty"`
	IP   string `json:"ip,omitempty"`
	Port int    `json:"port"`
}

// LBHealth is a member health check (TCP SYN or UDP).
type LBHealth struct {
	IntervalSecs int `json:"interval_secs"`
	TimeoutSecs  int `json:"timeout_secs"`
	Rise         int `json:"rise"`
	Fall         int `json:"fall"`
}

// LBListener is one protocol and port of the VIP with its members.
type LBListener struct {
	Protocol string     `json:"protocol"`
	Port     int        `json:"port"`
	Members  []LBMember `json:"members,omitempty"`
	Health   *LBHealth  `json:"health,omitempty"`
}

// LBExternal is the external VIP on the provider network outside the VIP network's router.
type LBExternal struct {
	Network string `json:"network"`
	IP      string `json:"ip,omitempty"`
}

// LoadBalancerSpec is a load balancer's spec.
type LoadBalancerSpec struct {
	// Folder is the network folder id ("" = the root of the network tree).
	Folder       string       `json:"folder,omitempty"`
	Description  string       `json:"description,omitempty"`
	Network      string       `json:"network"`
	VIP          string       `json:"vip,omitempty"`
	External     *LBExternal  `json:"external,omitempty"`
	Listeners    []LBListener `json:"listeners"`
	AffinitySecs *int         `json:"affinity_secs,omitempty"`
}

// LoadBalancer is a load balancer resource.
type LoadBalancer struct {
	ID       string            `json:"id"`
	Name     string            `json:"name"`
	Revision uint64            `json:"revision"`
	Labels   map[string]string `json:"labels,omitempty"`
	Spec     LoadBalancerSpec  `json:"spec"`
}

// CreateLoadBalancerRequest is POST /load-balancers (the server picks the VIP, the external IP and the
// health check source addresses when they are left out).
type CreateLoadBalancerRequest struct {
	Name   string            `json:"name"`
	Labels map[string]string `json:"labels,omitempty"`
	Spec   LoadBalancerSpec  `json:"spec"`
}

// LoadBalancerPatch is PATCH /load-balancers/{key}: the listeners as a whole, the external VIP (nil
// removes it; the same network without an IP keeps the address) and the affinity (nil turns it off).
type LoadBalancerPatch struct {
	External     *LBExternal  `json:"external"`
	Listeners    []LBListener `json:"listeners"`
	AffinitySecs *int         `json:"affinity_secs"`
}

// LoadBalancerByName reads one load balancer (id or name).
func (c *Client) LoadBalancerByName(ctx context.Context, key string) (*LoadBalancer, error) {
	var lb LoadBalancer
	if err := c.Get(ctx, "/load-balancers/"+seg(key), notLive(), &lb); err != nil {
		return nil, err
	}
	return &lb, nil
}

// CreateLoadBalancer makes a load balancer (synchronous; OVN follows).
func (c *Client) CreateLoadBalancer(ctx context.Context, req CreateLoadBalancerRequest) (*LoadBalancer, error) {
	var lb LoadBalancer
	if err := c.Send(ctx, http.MethodPost, "/load-balancers", req, &lb); err != nil {
		return nil, err
	}
	return &lb, nil
}

// PatchLoadBalancer changes a load balancer's listeners, external VIP and affinity.
func (c *Client) PatchLoadBalancer(ctx context.Context, key string, p LoadBalancerPatch) (*LoadBalancer, error) {
	var lb LoadBalancer
	if err := c.Send(ctx, http.MethodPatch, "/load-balancers/"+seg(key), p, &lb); err != nil {
		return nil, err
	}
	return &lb, nil
}

// DeleteLoadBalancer deletes a load balancer; a missing one is not an error.
func (c *Client) DeleteLoadBalancer(ctx context.Context, key string) error {
	err := c.Send(ctx, http.MethodDelete, "/load-balancers/"+seg(key), nil, nil)
	if IsNotFound(err) {
		return nil
	}
	return err
}

// Folder is an inventory folder.
type Folder struct {
	ID   string `json:"id"`
	Spec struct {
		Name   string `json:"name"`
		Kind   string `json:"kind"`
		Parent string `json:"parent,omitempty"`
	} `json:"spec"`
}

// Folders lists the folders this token reads.
func (c *Client) Folders(ctx context.Context) ([]Folder, error) {
	var l list[Folder]
	if err := c.Get(ctx, "/folders", nil, &l); err != nil {
		return nil, err
	}
	return l.Items, nil
}

// FolderByPath finds a folder by path: "/a/b" in the network tree, or "<kind>:/a/b" (network,
// workspace, vm, storage), or a folder id. Names compare without case like the server's.
func (c *Client) FolderByPath(ctx context.Context, path string) (string, error) {
	if isUUID(strings.ToLower(path)) {
		return strings.ToLower(path), nil
	}
	kind, p := "network", path
	if k, rest, ok := strings.Cut(path, ":"); ok {
		kind, p = k, rest
	}
	folders, err := c.Folders(ctx)
	if err != nil {
		return "", err
	}
	parent := ""
	for _, name := range strings.Split(strings.Trim(p, "/"), "/") {
		found := ""
		for _, f := range folders {
			okKind := f.Spec.Kind == kind || f.Spec.Kind == "workspace"
			if okKind && f.Spec.Parent == parent && strings.EqualFold(f.Spec.Name, name) {
				found = f.ID
				break
			}
		}
		if found == "" || name == "" {
			return "", fmt.Errorf("no %s folder %q", kind, path)
		}
		parent = found
	}
	return parent, nil
}

// notLive is the ?live=false query: the load balancer view without reading OVN's member health.
func notLive() map[string][]string {
	return map[string][]string{"live": {"false"}}
}
