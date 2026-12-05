package ccm

import (
	"context"
	"errors"
	"fmt"
	"net/netip"
	"reflect"
	"sort"
	"strings"
	"sync"
	"time"

	v1 "k8s.io/api/core/v1"
	discoveryv1 "k8s.io/api/discovery/v1"
	"k8s.io/apimachinery/pkg/labels"
	"k8s.io/client-go/informers"
	corelisters "k8s.io/client-go/listers/core/v1"
	"k8s.io/client-go/tools/cache"
	"k8s.io/client-go/util/workqueue"
	"k8s.io/klog/v2"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// Service annotations (design §9.2).
const (
	// AnnotationExternalNetwork is the provider network of the external VIP (overrides externalNetwork).
	AnnotationExternalNetwork = "lb.orbivisor.io/external-network"
	// AnnotationVIP is a fixed VIP on lbNetwork.
	AnnotationVIP = "lb.orbivisor.io/vip"
	// AnnotationExternalIP is a fixed external VIP.
	AnnotationExternalIP = "lb.orbivisor.io/external-ip"
	// AnnotationNodeSelector picks the member nodes by label (a Kubernetes label selector).
	AnnotationNodeSelector = "lb.orbivisor.io/node-selector"
)

// Orbivisor load balancer limits (crates/orbivisor-types/src/load_balancer.rs).
const (
	MaxListeners = 16
	MaxMembers   = 64
	// MaxAffinitySecs is the longest ClientIP affinity OVN takes.
	MaxAffinitySecs = 65535
)

// excludeLabel keeps a node out of every load balancer (the service controller honours it too).
const excludeLabel = "node.kubernetes.io/exclude-from-external-load-balancers"

// health is the member check of a TCP listener: a TCP SYN to the nodePort every 5 seconds.
var health = orbclient.LBHealth{IntervalSecs: 5, TimeoutSecs: 3, Rise: 2, Fall: 3}

// errNoEndpointWatch is a Local Service before the informers run.
var errNoEndpointWatch = errors.New("the endpoint slices of externalTrafficPolicy: Local Services are not read yet; retrying")

// lbInput is what a load balancer is computed from.
type lbInput struct {
	cfg     *Config
	folder  string
	service *v1.Service
	nodes   []*v1.Node
	// vms are this cluster's VMs by id.
	vms map[string]*orbclient.Instance
	// endpointNodes are the nodes with a ready endpoint of a Local Service (nil otherwise).
	endpointNodes map[string]bool
}

// LimitError is a Service over the Orbivisor load balancer limits.
type LimitError struct{ What, Hint string }

func (e *LimitError) Error() string {
	return "Orbivisor load balancer limit: " + e.What + " — " + e.Hint
}

// desiredLB is the load balancer of a Service (design §9.2): VIP on lbNetwork, one listener per
// Service port (TCP with a TCP health check of the nodePort, UDP without), members = the VMs of the
// nodes (only the endpoint nodes under externalTrafficPolicy: Local, only the nodes the node-selector
// annotation picks) by their lbNetwork NIC on the nodePort, ClientIP affinity, the external VIP and
// fixed addresses from the annotations, and the labels that make it this Service's.
func desiredLB(in lbInput) (*orbclient.CreateLoadBalancerRequest, error) {
	svc := in.service
	ann := svc.Annotations
	selector := labels.Everything()
	if s := ann[AnnotationNodeSelector]; s != "" {
		var err error
		if selector, err = labels.Parse(s); err != nil {
			return nil, fmt.Errorf("annotation %s: %w", AnnotationNodeSelector, err)
		}
	}
	if len(svc.Spec.Ports) > MaxListeners {
		return nil, &LimitError{
			What: fmt.Sprintf("%d ports, at most %d listeners", len(svc.Spec.Ports), MaxListeners),
			Hint: "split the Service",
		}
	}
	var members []orbclient.LBMember
	var skipped []string
	for _, n := range in.nodes {
		if !selector.Matches(labels.Set(n.Labels)) {
			continue
		}
		if _, ok := n.Labels[excludeLabel]; ok {
			continue
		}
		if in.endpointNodes != nil && !in.endpointNodes[n.Name] {
			continue
		}
		mac := memberNIC(in, n)
		if mac == "" {
			skipped = append(skipped, n.Name)
			continue
		}
		id, _ := naming.ParseProviderID(n.Spec.ProviderID)
		members = append(members, orbclient.LBMember{VM: id, MAC: mac})
	}
	if len(skipped) > 0 {
		klog.V(2).Infof("orbivisor: service %s/%s: nodes without a VM NIC on %s are not members: %s",
			svc.Namespace, svc.Name, in.cfg.LBNetwork, strings.Join(skipped, ", "))
	}
	sort.Slice(members, func(i, j int) bool { return members[i].VM < members[j].VM })
	if len(members) > MaxMembers {
		return nil, &LimitError{
			What: fmt.Sprintf("%d member nodes, at most %d", len(members), MaxMembers),
			Hint: "pick fewer nodes with the annotation " + AnnotationNodeSelector,
		}
	}
	var listeners []orbclient.LBListener
	for _, p := range svc.Spec.Ports {
		l := orbclient.LBListener{Port: int(p.Port)}
		switch p.Protocol {
		case v1.ProtocolTCP, "":
			l.Protocol = orbclient.ProtocolTCP
			h := health
			l.Health = &h
		case v1.ProtocolUDP:
			l.Protocol = orbclient.ProtocolUDP
		default:
			return nil, fmt.Errorf("port %d: protocol %s is not supported (TCP, UDP)", p.Port, p.Protocol)
		}
		if p.NodePort == 0 {
			return nil, fmt.Errorf("port %d has no nodePort (allocateLoadBalancerNodePorts: false is not supported)", p.Port)
		}
		for _, m := range members {
			m.Port = int(p.NodePort)
			l.Members = append(l.Members, m)
		}
		listeners = append(listeners, l)
	}
	spec := orbclient.LoadBalancerSpec{
		Folder:      in.folder,
		Description: "Kubernetes service " + svc.Namespace + "/" + svc.Name,
		Network:     in.cfg.LBNetwork,
		Listeners:   listeners,
	}
	external := in.cfg.ExternalNetwork
	if n, ok := ann[AnnotationExternalNetwork]; ok {
		external = n
	}
	vip, externalIP := ann[AnnotationVIP], ann[AnnotationExternalIP]
	if ip := svc.Spec.LoadBalancerIP; ip != "" {
		// The deprecated field fixes the address clients use: the external VIP when there is one.
		if external != "" && externalIP == "" {
			externalIP = ip
		} else if external == "" && vip == "" {
			vip = ip
		}
	}
	for name, ip := range map[string]string{AnnotationVIP: vip, AnnotationExternalIP: externalIP} {
		if a, err := netip.ParseAddr(ip); ip != "" && (err != nil || !a.Is4()) {
			return nil, fmt.Errorf("%s %q is not an IPv4 address", name, ip)
		}
	}
	if externalIP != "" && external == "" {
		return nil, fmt.Errorf("%s needs an external network (annotation %s or externalNetwork)", AnnotationExternalIP, AnnotationExternalNetwork)
	}
	spec.VIP = vip
	if external != "" {
		spec.External = &orbclient.LBExternal{Network: external, IP: externalIP}
	}
	if svc.Spec.SessionAffinity == v1.ServiceAffinityClientIP {
		secs := int(v1.DefaultClientIPServiceAffinitySeconds)
		if c := svc.Spec.SessionAffinityConfig; c != nil && c.ClientIP != nil && c.ClientIP.TimeoutSeconds != nil {
			secs = int(*c.ClientIP.TimeoutSeconds)
		}
		secs = min(max(secs, 1), MaxAffinitySecs)
		spec.AffinitySecs = &secs
	}
	return &orbclient.CreateLoadBalancerRequest{
		Name: naming.LoadBalancerName(in.cfg.Cluster, svc.Namespace, svc.Name),
		Labels: map[string]string{
			naming.ClusterLabel:    in.cfg.Cluster,
			naming.ServiceLabel:    svc.Namespace + "/" + svc.Name,
			naming.ServiceUIDLabel: string(svc.UID),
			naming.ManagedByLabel:  naming.ManagedByValue,
		},
		Spec: spec,
	}, nil
}

// memberNIC is the MAC of the node VM's NIC on lbNetwork ("" when the node has no VM of this cluster
// or no such NIC).
func memberNIC(in lbInput, n *v1.Node) string {
	id, err := naming.ParseProviderID(n.Spec.ProviderID)
	if err != nil {
		return ""
	}
	vm := in.vms[id]
	if vm == nil {
		return ""
	}
	for _, nic := range vm.Spec.NICs {
		if nic.Network == in.cfg.LBNetwork && nic.MAC != "" {
			return nic.MAC
		}
	}
	return ""
}

// owner says whose a load balancer is: "" for this Service's, else what makes it someone else's.
func owner(lb *orbclient.LoadBalancer, cluster string, svc *v1.Service) string {
	switch {
	case lb.Labels[naming.ClusterLabel] != cluster:
		return "it is not labelled " + naming.ClusterLabel + "=" + cluster
	case lb.Labels[naming.ServiceUIDLabel] != string(svc.UID):
		return "it belongs to another Service (UID " + lb.Labels[naming.ServiceUIDLabel] + ")"
	}
	return ""
}

// leftover reports a load balancer of an earlier Service with the same name in this cluster (deleted
// while the CCM did not run): it is replaced.
func leftover(lb *orbclient.LoadBalancer, cluster string, svc *v1.Service) bool {
	return lb.Labels[naming.ClusterLabel] == cluster &&
		lb.Labels[naming.ServiceLabel] == svc.Namespace+"/"+svc.Name &&
		lb.Labels[naming.ServiceUIDLabel] != string(svc.UID)
}

// sameNetworking reports whether a patch can turn have into want (the VIP network and a fixed VIP
// cannot change in place).
func sameNetworking(have, want *orbclient.LoadBalancerSpec) bool {
	return have.Network == want.Network && (want.VIP == "" || want.VIP == have.VIP)
}

// needsPatch reports whether have differs from want in what a patch sets.
func needsPatch(have, want *orbclient.LoadBalancerSpec) bool {
	if !reflect.DeepEqual(have.Listeners, want.Listeners) {
		return true
	}
	switch {
	case (have.External == nil) != (want.External == nil):
		return true
	case want.External != nil && (have.External.Network != want.External.Network ||
		want.External.IP != "" && want.External.IP != have.External.IP):
		return true
	}
	return !reflect.DeepEqual(have.AffinitySecs, want.AffinitySecs)
}

// status is the Service's load balancer status: the external VIP (when there is one), then the VIP.
func status(lb *orbclient.LoadBalancer) *v1.LoadBalancerStatus {
	s := &v1.LoadBalancerStatus{}
	if e := lb.Spec.External; e != nil && e.IP != "" {
		s.Ingress = append(s.Ingress, v1.LoadBalancerIngress{IP: e.IP})
	}
	if lb.Spec.VIP != "" {
		s.Ingress = append(s.Ingress, v1.LoadBalancerIngress{IP: lb.Spec.VIP})
	}
	return s
}

// loadBalancers is the cloud provider's LoadBalancer.
type loadBalancers struct {
	c *Cloud
	// endpointNodes reads the nodes with ready endpoints of a Service (set by watch; tests set it).
	endpointNodes func(svc *v1.Service) (map[string]bool, error)
	// applied are the endpoint nodes each Local Service's load balancer was last made with.
	mu      sync.Mutex
	applied map[string]string
}

func newLoadBalancers(c *Cloud) *loadBalancers {
	return &loadBalancers{c: c, applied: map[string]string{}}
}

// GetLoadBalancerName is k8s-<cluster>-<namespace>-<service> (design §6).
func (l *loadBalancers) GetLoadBalancerName(_ context.Context, _ string, svc *v1.Service) string {
	return naming.LoadBalancerName(l.c.cfg.Cluster, svc.Namespace, svc.Name)
}

// read is the Service's load balancer by name, nil when there is none.
func (l *loadBalancers) read(ctx context.Context, svc *v1.Service) (*orbclient.LoadBalancer, error) {
	lb, err := l.c.client.LoadBalancerByName(ctx, l.GetLoadBalancerName(ctx, "", svc))
	if orbclient.IsNotFound(err) {
		return nil, nil
	}
	return lb, err
}

// GetLoadBalancer finds the Service's load balancer; one of the same name that is not this
// Service's does not count.
func (l *loadBalancers) GetLoadBalancer(ctx context.Context, _ string, svc *v1.Service) (*v1.LoadBalancerStatus, bool, error) {
	lb, err := l.read(ctx, svc)
	if err != nil || lb == nil || owner(lb, l.c.cfg.Cluster, svc) != "" {
		return nil, false, err
	}
	return status(lb), true, nil
}

// EnsureLoadBalancer makes or updates the Service's load balancer. A load balancer of the same name
// that is someone else's is an error (left alone); one of an earlier Service of the same name in
// this cluster is replaced, as is this Service's when its VIP network or fixed VIP changed.
func (l *loadBalancers) EnsureLoadBalancer(ctx context.Context, _ string, svc *v1.Service, nodes []*v1.Node) (*v1.LoadBalancerStatus, error) {
	want, err := l.desired(ctx, svc, nodes)
	if err != nil {
		return nil, err
	}
	have, err := l.read(ctx, svc)
	if err != nil {
		return nil, err
	}
	if have != nil {
		if why := owner(have, l.c.cfg.Cluster, svc); why != "" && !leftover(have, l.c.cfg.Cluster, svc) {
			return nil, fmt.Errorf("an Orbivisor load balancer named %s already exists and %s; rename or delete it", want.Name, why)
		}
		if owner(have, l.c.cfg.Cluster, svc) != "" || !sameNetworking(&have.Spec, &want.Spec) {
			klog.Infof("orbivisor: service %s/%s: replacing load balancer %s", svc.Namespace, svc.Name, want.Name)
			if err := l.c.client.DeleteLoadBalancer(ctx, have.ID); err != nil {
				return nil, err
			}
			have = nil
		}
	}
	if have == nil {
		lb, err := l.c.client.CreateLoadBalancer(ctx, *want)
		if err != nil {
			return nil, err
		}
		return status(lb), nil
	}
	if !needsPatch(&have.Spec, &want.Spec) {
		return status(have), nil
	}
	lb, err := l.c.client.PatchLoadBalancer(ctx, have.ID, orbclient.LoadBalancerPatch{
		External: want.Spec.External, Listeners: want.Spec.Listeners, AffinitySecs: want.Spec.AffinitySecs,
	})
	if err != nil {
		return nil, err
	}
	return status(lb), nil
}

// UpdateLoadBalancer follows a changed node set.
func (l *loadBalancers) UpdateLoadBalancer(ctx context.Context, clusterName string, svc *v1.Service, nodes []*v1.Node) error {
	_, err := l.EnsureLoadBalancer(ctx, clusterName, svc, nodes)
	return err
}

// EnsureLoadBalancerDeleted deletes the Service's load balancer — only when it carries this
// Service's UID (a load balancer of the same name that is someone else's stays).
func (l *loadBalancers) EnsureLoadBalancerDeleted(ctx context.Context, _ string, svc *v1.Service) error {
	l.forget(svc)
	lb, err := l.read(ctx, svc)
	if err != nil || lb == nil {
		return err
	}
	if why := owner(lb, l.c.cfg.Cluster, svc); why != "" {
		klog.Infof("orbivisor: service %s/%s: not deleting load balancer %s: %s", svc.Namespace, svc.Name, lb.Name, why)
		return nil
	}
	return l.c.client.DeleteLoadBalancer(ctx, lb.ID)
}

// desired reads this cluster's VMs (and the endpoint nodes of a Local Service) and computes the
// Service's load balancer.
func (l *loadBalancers) desired(ctx context.Context, svc *v1.Service, nodes []*v1.Node) (*orbclient.CreateLoadBalancerRequest, error) {
	in := lbInput{cfg: &l.c.cfg, folder: l.c.lbFolder, service: svc, nodes: nodes, vms: map[string]*orbclient.Instance{}}
	if svc.Spec.ExternalTrafficPolicy == v1.ServiceExternalTrafficPolicyLocal {
		if l.endpointNodes == nil {
			return nil, errNoEndpointWatch
		}
		var err error
		if in.endpointNodes, err = l.endpointNodes(svc); err != nil {
			return nil, err
		}
		l.remember(svc, in.endpointNodes)
	}
	vms, err := l.c.client.Instances(ctx, naming.ClusterSelector(l.c.cfg.Cluster))
	if err != nil {
		return nil, err
	}
	for i := range vms {
		in.vms[vms[i].ID] = &vms[i]
	}
	return desiredLB(in)
}

func serviceKey(svc *v1.Service) string { return svc.Namespace + "/" + svc.Name }

func nodeSetKey(set map[string]bool) string {
	var names []string
	for n := range set {
		names = append(names, n)
	}
	sort.Strings(names)
	return strings.Join(names, ",")
}

func (l *loadBalancers) remember(svc *v1.Service, set map[string]bool) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.applied[serviceKey(svc)] = nodeSetKey(set)
}

func (l *loadBalancers) forget(svc *v1.Service) {
	l.mu.Lock()
	defer l.mu.Unlock()
	delete(l.applied, serviceKey(svc))
}

// changed reports whether a Local Service's endpoint nodes differ from the ones its load balancer
// was made with (a Service not made yet has not changed — the service controller makes it).
func (l *loadBalancers) changed(svc *v1.Service, set map[string]bool) bool {
	l.mu.Lock()
	defer l.mu.Unlock()
	old, ok := l.applied[serviceKey(svc)]
	return ok && old != nodeSetKey(set)
}

// endpointNodesOf are the nodes with a ready endpoint in the Service's endpoint slices.
func endpointNodesOf(slices []*discoveryv1.EndpointSlice) map[string]bool {
	out := map[string]bool{}
	for _, s := range slices {
		for _, e := range s.Endpoints {
			if e.NodeName == nil || e.Conditions.Ready != nil && !*e.Conditions.Ready {
				continue
			}
			out[*e.NodeName] = true
		}
	}
	return out
}

// isLocalLB reports a Service this provider balances with externalTrafficPolicy: Local.
func isLocalLB(svc *v1.Service) bool {
	return svc.Spec.Type == v1.ServiceTypeLoadBalancer && svc.Spec.LoadBalancerClass == nil &&
		svc.Spec.ExternalTrafficPolicy == v1.ServiceExternalTrafficPolicyLocal
}

// watch follows the endpoint slices of Local Services: the stock service controller updates a load
// balancer only when nodes change, so the members of a Local Service would not follow its pods.
func (l *loadBalancers) watch(f informers.SharedInformerFactory, stop <-chan struct{}) {
	slices := f.Discovery().V1().EndpointSlices()
	services := f.Core().V1().Services().Lister()
	nodes := f.Core().V1().Nodes().Lister()
	sliceLister := slices.Lister()
	l.endpointNodes = func(svc *v1.Service) (map[string]bool, error) {
		// Before the first list a Local load balancer would lose all its members.
		if !slices.Informer().HasSynced() {
			return nil, errNoEndpointWatch
		}
		sel := labels.SelectorFromSet(labels.Set{discoveryv1.LabelServiceName: svc.Name})
		list, err := sliceLister.EndpointSlices(svc.Namespace).List(sel)
		if err != nil {
			return nil, err
		}
		return endpointNodesOf(list), nil
	}
	queue := workqueue.NewTypedRateLimitingQueueWithConfig(
		workqueue.DefaultTypedControllerRateLimiter[string](),
		workqueue.TypedRateLimitingQueueConfig[string]{Name: "orbivisor-local-endpoints"},
	)
	enqueue := func(obj any) {
		if t, ok := obj.(cache.DeletedFinalStateUnknown); ok {
			obj = t.Obj
		}
		s, ok := obj.(*discoveryv1.EndpointSlice)
		if !ok || s.Labels[discoveryv1.LabelServiceName] == "" {
			return
		}
		queue.Add(s.Namespace + "/" + s.Labels[discoveryv1.LabelServiceName])
	}
	_, _ = slices.Informer().AddEventHandler(cache.ResourceEventHandlerFuncs{
		AddFunc:    enqueue,
		UpdateFunc: func(_, obj any) { enqueue(obj) },
		DeleteFunc: enqueue,
	})
	go func() {
		<-stop
		queue.ShutDown()
	}()
	go func() {
		for l.syncLocal(queue, services, nodes) {
		}
	}()
}

// syncLocal updates the load balancer of one queued Local Service whose endpoint nodes changed.
func (l *loadBalancers) syncLocal(queue workqueue.TypedRateLimitingInterface[string], services corelisters.ServiceLister,
	nodes corelisters.NodeLister) bool {
	key, quit := queue.Get()
	if quit {
		return false
	}
	defer queue.Done(key)
	ns, name, _ := strings.Cut(key, "/")
	svc, err := services.Services(ns).Get(name)
	if err != nil || !isLocalLB(svc) {
		queue.Forget(key)
		return true
	}
	set, err := l.endpointNodes(svc)
	if err == nil && !l.changed(svc, set) {
		queue.Forget(key)
		return true
	}
	if err == nil {
		var all []*v1.Node
		if all, err = nodes.List(labels.Everything()); err == nil {
			ctx, cancel := context.WithTimeout(context.Background(), loadBalancerTimeout)
			err = l.UpdateLoadBalancer(ctx, "", svc, all)
			cancel()
		}
	}
	if err != nil {
		klog.Warningf("orbivisor: service %s: following its endpoints: %v", key, err)
		queue.AddRateLimited(key)
		return true
	}
	queue.Forget(key)
	return true
}

// loadBalancerTimeout bounds one load balancer update from the endpoint watch.
const loadBalancerTimeout = 2 * time.Minute
