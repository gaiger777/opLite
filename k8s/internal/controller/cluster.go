package controller

import (
	"context"
	"errors"
	"fmt"
	"time"

	apierrors "k8s.io/apimachinery/pkg/api/errors"
	"k8s.io/utils/ptr"
	clusterv1 "sigs.k8s.io/cluster-api/api/core/v1beta2"
	"sigs.k8s.io/cluster-api/util"
	"sigs.k8s.io/cluster-api/util/patch"
	"sigs.k8s.io/cluster-api/util/paused"
	"sigs.k8s.io/cluster-api/util/predicates"
	ctrl "sigs.k8s.io/controller-runtime"
	"sigs.k8s.io/controller-runtime/pkg/client"
	"sigs.k8s.io/controller-runtime/pkg/controller/controllerutil"
	"sigs.k8s.io/controller-runtime/pkg/handler"

	infrav1 "github.com/gaiger777/opLite/k8s/api/v1alpha1"
	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// Requeue intervals.
var (
	// refreshAfter re-reads failure domains and members of a ready cluster, and the address of a
	// ready machine.
	refreshAfter = 5 * time.Minute
	// retryAfter is the wait after an error the condition shows (an old server, a bad Secret).
	retryAfter = time.Minute
	// pollAfter is the wait for a Task, a power change or another object.
	pollAfter = 5 * time.Second
)

// apiServerLB is the name of a cluster's endpoint load balancer: k8s-<cluster>-apiserver.
func apiServerLB(cluster string) string { return naming.Name("k8s-" + cluster + "-apiserver") }

// ClusterReconciler reconciles OrbivisorClusters.
type ClusterReconciler struct {
	client.Client
	*Orbivisor
	// WatchFilter is the --watch-filter label value (Cluster API multi-instance support).
	WatchFilter string
}

// +kubebuilder:rbac:groups=infrastructure.cluster.x-k8s.io,resources=orbivisorclusters;orbivisorclusters/status;orbivisorclusters/finalizers,verbs=get;list;watch;update;patch
// +kubebuilder:rbac:groups=cluster.x-k8s.io,resources=clusters;clusters/status,verbs=get;list;watch
// +kubebuilder:rbac:groups="",resources=secrets,verbs=get;list;watch
// +kubebuilder:rbac:groups="",resources=events,verbs=create;patch

// SetupWithManager registers the reconciler.
func (r *ClusterReconciler) SetupWithManager(ctx context.Context, mgr ctrl.Manager) error {
	log := ctrl.LoggerFrom(ctx)
	return ctrl.NewControllerManagedBy(mgr).
		For(&infrav1.OrbivisorCluster{}).
		WithEventFilter(predicates.ResourceNotPausedAndHasFilterLabel(mgr.GetScheme(), log, r.WatchFilter)).
		Watches(&clusterv1.Cluster{}, handler.EnqueueRequestsFromMapFunc(
			util.ClusterToInfrastructureMapFunc(ctx, infrav1.GroupVersion.WithKind("OrbivisorCluster"), mgr.GetClient(), &infrav1.OrbivisorCluster{}))).
		Complete(r)
}

// Reconcile brings one OrbivisorCluster to its Orbivisor objects.
func (r *ClusterReconciler) Reconcile(ctx context.Context, req ctrl.Request) (_ ctrl.Result, reterr error) {
	log := ctrl.LoggerFrom(ctx)
	oc := &infrav1.OrbivisorCluster{}
	if err := r.Get(ctx, req.NamespacedName, oc); err != nil {
		return ctrl.Result{}, client.IgnoreNotFound(err)
	}
	cluster, err := util.GetOwnerCluster(ctx, r.Client, oc.ObjectMeta)
	if err != nil {
		return ctrl.Result{}, err
	}
	if cluster == nil {
		log.Info("Waiting for the Cluster controller to set the owner reference")
		return ctrl.Result{}, nil
	}
	if isPaused, requeue, err := paused.EnsurePausedCondition(ctx, r.Client, cluster, oc); err != nil || isPaused || requeue {
		return ctrl.Result{}, err
	}
	helper, err := patch.NewHelper(oc, r.Client)
	if err != nil {
		return ctrl.Result{}, err
	}
	defer func() {
		if err := helper.Patch(ctx, oc); err != nil && !apierrors.IsNotFound(err) {
			reterr = errors.Join(reterr, err)
		}
	}()
	if !oc.DeletionTimestamp.IsZero() {
		return r.reconcileDelete(ctx, cluster, oc)
	}
	controllerutil.AddFinalizer(oc, infrav1.ClusterFinalizer)
	return r.reconcileNormal(ctx, cluster, oc)
}

// fail records err on the Ready condition (and cond) and asks for a retry.
func fail(oc *infrav1.OrbivisorCluster, cond string, err error) (ctrl.Result, error) {
	setFalse(oc, cond, reason(err), err.Error())
	if apiErr := orbclient.APIError(err); apiErr != nil || reason(err) != infrav1.OrbivisorErrorReason {
		// The condition says it; retry later without an error backoff storm.
		return ctrl.Result{RequeueAfter: retryAfter}, nil
	}
	return ctrl.Result{}, err
}

func (r *ClusterReconciler) reconcileNormal(ctx context.Context, cluster *clusterv1.Cluster, oc *infrav1.OrbivisorCluster) (ctrl.Result, error) {
	s, err := r.session(ctx, r.Client, oc, cluster.Name)
	if err != nil {
		return fail(oc, infrav1.ReadyCondition, err)
	}
	features, err := s.RequireFeatures(ctx, Features...)
	if err != nil {
		return fail(oc, infrav1.ReadyCondition, err)
	}
	oc.Status.Region = s.region
	if oc.Status.Region == "" {
		oc.Status.Region = features.Name
	}
	oc.Status.ClusterLabel = s.cluster

	// The VM folder (the credentials CLI makes /k8s/<cluster>; another path is made when the token may).
	path := oc.Spec.FolderPath(s.cluster)
	id, made, err := s.folderID(ctx, path)
	if err != nil {
		setFalse(oc, infrav1.ReadyCondition, infrav1.FolderErrorReason, fmt.Sprintf("folder %s: %v", path, err))
		return ctrl.Result{RequeueAfter: retryAfter}, nil
	}
	oc.Status.FolderID = id
	oc.Status.FolderCreated = oc.Status.FolderCreated || made

	// The endpoint.
	switch {
	case oc.Spec.Endpoint.LoadBalancer != nil:
		if err := r.reconcileLoadBalancer(ctx, s, oc); err != nil {
			setFalse(oc, infrav1.LoadBalancerReadyCondition, lbReason(err), err.Error())
			return ctrl.Result{RequeueAfter: retryAfter}, nil
		}
		setTrue(oc, infrav1.LoadBalancerReadyCondition, infrav1.ProvisionedReason)
	case oc.Spec.Endpoint.KubeVip != nil && oc.Spec.ControlPlaneEndpoint.IsZero():
		oc.Spec.ControlPlaneEndpoint = clusterv1.APIEndpoint{Host: oc.Spec.Endpoint.KubeVip.Address, Port: oc.Spec.EndpointPort()}
	}

	// Failure domains.
	nodes, err := s.nodes(ctx)
	if err != nil {
		return fail(oc, infrav1.ReadyCondition, err)
	}
	oc.Status.FailureDomains = failureDomains(nodes)

	oc.Status.Initialization.Provisioned = ptr.To(true)
	setTrue(oc, infrav1.ReadyCondition, infrav1.ProvisionedReason)
	return ctrl.Result{RequeueAfter: refreshAfter}, nil
}

func lbReason(err error) string {
	if r := reason(err); r != infrav1.OrbivisorErrorReason {
		return r
	}
	return infrav1.LoadBalancerErrorReason
}

// reconcileLoadBalancer makes the endpoint load balancer k8s-<cluster>-apiserver (TCP on the API server
// port, TCP health check, members added by the machines) and fills the control plane endpoint with its
// VIP (the external VIP when there is one).
func (r *ClusterReconciler) reconcileLoadBalancer(ctx context.Context, s *session, oc *infrav1.OrbivisorCluster) error {
	spec := oc.Spec.Endpoint.LoadBalancer
	name := apiServerLB(s.cluster)
	lb, err := s.loadBalancer(ctx, name)
	switch {
	case orbclient.IsNotFound(err):
		want := loadBalancer{
			Name: name,
			Labels: map[string]string{
				naming.ClusterLabel:   s.cluster,
				naming.ManagedByLabel: naming.ManagedByValue,
			},
			Spec: lbSpec{
				Network:   spec.Network,
				Listeners: []lbListener{{Protocol: "tcp", Port: oc.Spec.EndpointPort(), Health: &lbHealth{}}},
			},
		}
		if spec.ExternalNetwork != "" {
			want.Spec.External = &lbExternal{Network: spec.ExternalNetwork}
		}
		if spec.Folder != "" {
			if want.Spec.Folder, err = s.FolderByPath(ctx, spec.Folder); err != nil {
				return fmt.Errorf("endpoint.loadBalancer.folder: %w", err)
			}
		}
		lb, err = s.createLoadBalancer(ctx, want)
		if orbclient.HasCode(err, orbclient.CodeNameTaken, orbclient.CodeAlreadyExists) {
			// Taken by a load balancer this token cannot see.
			return &orbclient.NameConflictError{Kind: "load balancer", Name: name, Reason: "owner"}
		}
		if err != nil {
			return err
		}
	case err != nil:
		return err
	case lb.Labels[naming.ClusterLabel] != s.cluster:
		return &orbclient.NameConflictError{Kind: "load balancer", Name: name, Reason: "cluster label"}
	}
	oc.Status.LoadBalancer = &infrav1.LoadBalancerStatus{ID: lb.ID, Name: lb.Name, VIP: lb.Spec.VIP}
	host := lb.Spec.VIP
	if lb.Spec.External != nil {
		oc.Status.LoadBalancer.ExternalIP = lb.Spec.External.IP
		host = lb.Spec.External.IP
	}
	if host == "" {
		return fmt.Errorf("load balancer %s has no VIP yet", name)
	}
	if oc.Spec.ControlPlaneEndpoint.IsZero() {
		oc.Spec.ControlPlaneEndpoint = clusterv1.APIEndpoint{Host: host, Port: oc.Spec.EndpointPort()}
	}
	// Machines made while the cluster was not ready (or deleted meanwhile) are caught up here.
	return r.syncMembers(ctx, s, oc, "")
}

// reconcileDelete waits until the cluster's machines are gone, then deletes the endpoint load balancer
// and the folder when the provider made it and it is empty (design §10.2).
func (r *ClusterReconciler) reconcileDelete(ctx context.Context, cluster *clusterv1.Cluster, oc *infrav1.OrbivisorCluster) (ctrl.Result, error) {
	var machines infrav1.OrbivisorMachineList
	if err := r.List(ctx, &machines, client.InNamespace(oc.Namespace),
		client.MatchingLabels{clusterv1.ClusterNameLabel: cluster.Name}); err != nil {
		return ctrl.Result{}, err
	}
	if n := len(machines.Items); n > 0 {
		setFalse(oc, infrav1.ReadyCondition, infrav1.WaitingForMachinesReason, fmt.Sprintf("%d machine(s) still exist", n))
		return ctrl.Result{RequeueAfter: pollAfter}, nil
	}
	setFalse(oc, infrav1.ReadyCondition, infrav1.DeletingReason, "")
	s, err := r.session(ctx, r.Client, oc, cluster.Name)
	if err != nil {
		var cred *errCredentials
		if errors.As(err, &cred) {
			// Nothing can be deleted without credentials; do not hold the cluster forever.
			ctrl.LoggerFrom(ctx).Info("Leaving Orbivisor objects behind: no credentials", "reason", err.Error())
			controllerutil.RemoveFinalizer(oc, infrav1.ClusterFinalizer)
			return ctrl.Result{}, nil
		}
		return ctrl.Result{}, err
	}
	if oc.Spec.Endpoint.LoadBalancer != nil {
		// By name too: the status may not have kept the id (a create whose answer was lost).
		key := apiServerLB(s.cluster)
		if lb := oc.Status.LoadBalancer; lb != nil && lb.ID != "" {
			key = lb.ID
		}
		lb, err := s.loadBalancer(ctx, key)
		switch {
		case orbclient.IsNotFound(err):
		case err != nil:
			return fail(oc, infrav1.ReadyCondition, err)
		case lb.Labels[naming.ClusterLabel] == s.cluster:
			if err := s.deleteLoadBalancer(ctx, lb.ID); err != nil {
				return fail(oc, infrav1.ReadyCondition, err)
			}
		}
		oc.Status.LoadBalancer = nil
	}
	if id := oc.Status.FolderID; id != "" && oc.Status.FolderCreated {
		left, err := s.vms(ctx, map[string]string{naming.ClusterLabel: s.cluster})
		if err != nil {
			return ctrl.Result{}, err
		}
		if len(left) == 0 {
			// The token may not delete folders (the credentials CLI made it): leave it then.
			if err := s.deleteFolder(ctx, id); err != nil {
				ctrl.LoggerFrom(ctx).Info("Leaving the folder", "folder", id, "reason", err.Error())
			}
		}
	}
	controllerutil.RemoveFinalizer(oc, infrav1.ClusterFinalizer)
	return ctrl.Result{}, nil
}
