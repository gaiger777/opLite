package controller

import (
	"context"
	"errors"
	"fmt"

	corev1 "k8s.io/api/core/v1"
	apierrors "k8s.io/apimachinery/pkg/api/errors"
	"k8s.io/utils/ptr"
	clusterv1 "sigs.k8s.io/cluster-api/api/core/v1beta2"
	"sigs.k8s.io/cluster-api/util"
	"sigs.k8s.io/cluster-api/util/patch"
	"sigs.k8s.io/cluster-api/util/paused"
	"sigs.k8s.io/cluster-api/util/predicates"
	ctrl "sigs.k8s.io/controller-runtime"
	"sigs.k8s.io/controller-runtime/pkg/builder"
	"sigs.k8s.io/controller-runtime/pkg/client"
	"sigs.k8s.io/controller-runtime/pkg/controller/controllerutil"
	"sigs.k8s.io/controller-runtime/pkg/handler"

	infrav1 "github.com/gaiger777/opLite/k8s/api/v1alpha1"
	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// VM roles (label k8s.orbivisor.io/role).
const (
	roleControlPlane = "control-plane"
	roleWorker       = "worker"
)

// MachineReconciler reconciles OrbivisorMachines.
type MachineReconciler struct {
	client.Client
	*Orbivisor
	// WatchFilter is the --watch-filter label value.
	WatchFilter string
}

// +kubebuilder:rbac:groups=infrastructure.cluster.x-k8s.io,resources=orbivisormachines;orbivisormachines/status;orbivisormachines/finalizers,verbs=get;list;watch;update;patch
// +kubebuilder:rbac:groups=infrastructure.cluster.x-k8s.io,resources=orbivisormachinetemplates;orbivisorclustertemplates,verbs=get;list;watch
// +kubebuilder:rbac:groups=cluster.x-k8s.io,resources=machines;machines/status,verbs=get;list;watch
// +kubebuilder:rbac:groups=ipam.cluster.x-k8s.io,resources=ipaddressclaims,verbs=get;list;watch;create;update;patch;delete
// +kubebuilder:rbac:groups=ipam.cluster.x-k8s.io,resources=ipaddresses,verbs=get;list;watch

// SetupWithManager registers the reconciler.
func (r *MachineReconciler) SetupWithManager(ctx context.Context, mgr ctrl.Manager) error {
	log := ctrl.LoggerFrom(ctx)
	toMachines, err := util.ClusterToTypedObjectsMapper(mgr.GetClient(), &infrav1.OrbivisorMachineList{}, mgr.GetScheme())
	if err != nil {
		return err
	}
	return ctrl.NewControllerManagedBy(mgr).
		For(&infrav1.OrbivisorMachine{}).
		WithEventFilter(predicates.ResourceNotPausedAndHasFilterLabel(mgr.GetScheme(), log, r.WatchFilter)).
		Watches(&clusterv1.Machine{}, handler.EnqueueRequestsFromMapFunc(
			util.MachineToInfrastructureMapFunc(infrav1.GroupVersion.WithKind("OrbivisorMachine")))).
		Watches(&clusterv1.Cluster{}, handler.EnqueueRequestsFromMapFunc(toMachines),
			builder.WithPredicates(predicates.ClusterPausedTransitionsOrInfrastructureProvisioned(mgr.GetScheme(), log))).
		Complete(r)
}

// Reconcile brings one OrbivisorMachine to its VM.
func (r *MachineReconciler) Reconcile(ctx context.Context, req ctrl.Request) (_ ctrl.Result, reterr error) {
	log := ctrl.LoggerFrom(ctx)
	om := &infrav1.OrbivisorMachine{}
	if err := r.Get(ctx, req.NamespacedName, om); err != nil {
		return ctrl.Result{}, client.IgnoreNotFound(err)
	}
	machine, err := util.GetOwnerMachine(ctx, r.Client, om.ObjectMeta)
	if err != nil {
		return ctrl.Result{}, err
	}
	if machine == nil {
		log.Info("Waiting for the Machine controller to set the owner reference")
		return ctrl.Result{}, nil
	}
	cluster, err := util.GetClusterFromMetadata(ctx, r.Client, machine.ObjectMeta)
	if err != nil {
		log.Info("Waiting for the Machine's Cluster", "reason", err.Error())
		return ctrl.Result{}, nil
	}
	if isPaused, requeue, err := paused.EnsurePausedCondition(ctx, r.Client, cluster, om); err != nil || isPaused || requeue {
		return ctrl.Result{}, err
	}
	helper, err := patch.NewHelper(om, r.Client)
	if err != nil {
		return ctrl.Result{}, err
	}
	defer func() {
		if err := helper.Patch(ctx, om); err != nil && !apierrors.IsNotFound(err) {
			reterr = errors.Join(reterr, err)
		}
	}()
	oc := &infrav1.OrbivisorCluster{}
	ref := cluster.Spec.InfrastructureRef
	if err := r.Get(ctx, client.ObjectKey{Namespace: cluster.Namespace, Name: ref.Name}, oc); err != nil {
		if !apierrors.IsNotFound(err) {
			return ctrl.Result{}, err
		}
		oc = nil
	}
	if !om.DeletionTimestamp.IsZero() {
		return r.reconcileDelete(ctx, machine, cluster, oc, om)
	}
	controllerutil.AddFinalizer(om, infrav1.MachineFinalizer)
	if oc == nil || !ptr.Deref(cluster.Status.Initialization.InfrastructureProvisioned, false) {
		setFalse(om, infrav1.VMProvisionedCondition, infrav1.WaitingForClusterInfrastructureReason, "")
		return ctrl.Result{}, nil
	}
	return r.reconcileNormal(ctx, machine, cluster, oc, om)
}

// failMachine records err on condition cond and Ready and asks for a retry.
func failMachine(om *infrav1.OrbivisorMachine, cond string, err error) (ctrl.Result, error) {
	setFalse(om, cond, reason(err), err.Error())
	if orbclient.APIError(err) != nil || reason(err) != infrav1.OrbivisorErrorReason {
		return ctrl.Result{RequeueAfter: retryAfter}, nil
	}
	return ctrl.Result{}, err
}

// vmLabels are the labels of a machine's VM (design §6).
func vmLabels(s *session, machine *clusterv1.Machine) map[string]string {
	role := roleWorker
	if util.IsControlPlaneMachine(machine) {
		role = roleControlPlane
	}
	return map[string]string{
		naming.ClusterLabel:   s.cluster,
		naming.RoleLabel:      role,
		naming.MachineLabel:   machine.Namespace + "/" + machine.Name,
		naming.ManagedByLabel: naming.ManagedByValue,
	}
}

// vmName is the VM of a Machine: the Machine name (as an Orbivisor name).
func vmName(machine *clusterv1.Machine) string { return naming.Name(machine.Name) }

func (r *MachineReconciler) reconcileNormal(ctx context.Context, machine *clusterv1.Machine, cluster *clusterv1.Cluster, oc *infrav1.OrbivisorCluster, om *infrav1.OrbivisorMachine) (ctrl.Result, error) {
	// 1. Nothing happens before the bootstrap data (design §10.3).
	if machine.Spec.Bootstrap.DataSecretName == nil {
		setFalse(om, infrav1.VMProvisionedCondition, infrav1.WaitingForBootstrapDataReason, "")
		return ctrl.Result{}, nil
	}
	s, err := r.session(ctx, r.Client, oc, cluster.Name)
	if err != nil {
		return failMachine(om, infrav1.VMProvisionedCondition, err)
	}
	if _, err := s.RequireFeatures(ctx, Features...); err != nil {
		return failMachine(om, infrav1.VMProvisionedCondition, err)
	}
	name := vmName(machine)
	labels := vmLabels(s, machine)
	v, err := s.vm(ctx, name)
	if orbclient.IsNotFound(err) {
		return r.clone(ctx, s, machine, cluster, oc, om, name, labels)
	}
	if err != nil {
		return failMachine(om, infrav1.VMProvisionedCondition, err)
	}
	// 2. A VM of that name is adopted only when it is this machine's.
	if v.Labels[naming.MachineLabel] != labels[naming.MachineLabel] || v.Labels[naming.ClusterLabel] != s.cluster {
		err := &orbclient.NameConflictError{Kind: "VM", Name: name, Reason: "machine label (" + naming.MachineLabel + ")"}
		setFalse(om, infrav1.VMProvisionedCondition, infrav1.NameConflictReason, err.Error())
		return ctrl.Result{RequeueAfter: retryAfter}, nil
	}
	r.forgetClone(om.UID)
	om.Status.Task = ""
	om.Status.VMID = v.ID
	if len(om.Status.Volumes) == 0 {
		vols, err := ownVolumes(ctx, s, v)
		if err != nil {
			return failMachine(om, infrav1.VMProvisionedCondition, err)
		}
		om.Status.Volumes = vols
	}
	setTrue(om, infrav1.VMProvisionedCondition, infrav1.ProvisionedReason)

	// 5. Power on.
	switch v.Status.Phase {
	case phaseRunning:
	case phaseStopped, phaseFailed:
		if v.Spec.Power != phaseRunning {
			if _, err := s.action(ctx, v.ID, "start", false); err != nil {
				return failMachine(om, infrav1.VMReadyCondition, err)
			}
		}
		setFalse(om, infrav1.VMReadyCondition, infrav1.PoweringOnReason, "VM "+v.Name+" is "+v.Status.Phase)
		return ctrl.Result{RequeueAfter: pollAfter}, nil
	default:
		setFalse(om, infrav1.VMReadyCondition, infrav1.PoweringOnReason, "VM "+v.Name+" is "+v.Status.Phase)
		return ctrl.Result{RequeueAfter: pollAfter}, nil
	}

	om.Spec.ProviderID = naming.ProviderID(v.ID)
	var guest *guestInfo
	if g, err := s.guest(ctx, v.ID); err == nil {
		guest = g
	}
	om.Status.Addresses = addresses(v, guest)
	om.Status.Node = ""
	if v.Status.Node != nil {
		nodes, err := s.nodes(ctx)
		if err != nil {
			return failMachine(om, infrav1.VMReadyCondition, err)
		}
		for _, n := range nodes {
			if n.ID == *v.Status.Node {
				om.Status.Node = n.Name
				om.Status.FailureDomain = naming.Zone(n.Name, n.Labels)
			}
		}
	}
	if util.IsControlPlaneMachine(machine) {
		if err := r.syncMembers(ctx, s, oc, ""); err != nil {
			return failMachine(om, infrav1.VMReadyCondition, fmt.Errorf("endpoint load balancer members: %w", err))
		}
	}
	om.Status.Initialization.Provisioned = ptr.To(true)
	setTrue(om, infrav1.VMReadyCondition, infrav1.VMRunningReason)
	setTrue(om, infrav1.ReadyCondition, infrav1.ProvisionedReason)
	return ctrl.Result{RequeueAfter: refreshAfter}, nil
}

// clone starts (or waits for) the clone of the machine's VM (design §10.3 step 3): the Task id stays in
// the status and the machine is requeued — nothing blocks.
func (r *MachineReconciler) clone(ctx context.Context, s *session, machine *clusterv1.Machine, cluster *clusterv1.Cluster, oc *infrav1.OrbivisorCluster, om *infrav1.OrbivisorMachine, name string, labels map[string]string) (ctrl.Result, error) {
	task := om.Status.Task
	if task == "" {
		// The status may lag behind (a reconcile from a cache without the last patch).
		task = r.cloneTask(om.UID).task
	}
	if task != "" {
		t, err := s.task(ctx, task)
		switch {
		case orbclient.IsNotFound(err):
			r.forgetClone(om.UID)
			om.Status.Task = ""
		case err != nil:
			return failMachine(om, infrav1.VMProvisionedCondition, err)
		case t.Status.State == orbclient.TaskFailed:
			// Retry after retryAfter (the status patch itself would bring the next reconcile at once).
			msg := "the clone failed"
			if t.Status.Error != nil {
				msg = *t.Status.Error
			}
			om.Status.Task = task
			setFalse(om, infrav1.VMProvisionedCondition, infrav1.CloneFailedReason, msg)
			if wait := r.cloneFailed(om.UID, task); wait > 0 {
				return ctrl.Result{RequeueAfter: wait}, nil
			}
			r.forgetClone(om.UID)
			om.Status.Task = ""
		case t.Status.State == orbclient.TaskSucceeded:
			// The VM shows up under its name (the next reconcile adopts it).
			return ctrl.Result{RequeueAfter: pollAfter}, nil
		default:
			om.Status.Task = task
			setFalse(om, infrav1.VMProvisionedCondition, infrav1.CloningReason, "task "+t.ID+" is "+t.Status.State)
			return ctrl.Result{RequeueAfter: pollAfter}, nil
		}
	}
	nets, ready, err := staticNetworks(ctx, r.Client, om, cluster.Name)
	if err != nil {
		return failMachine(om, infrav1.VMProvisionedCondition, err)
	}
	if !ready {
		setFalse(om, infrav1.VMProvisionedCondition, infrav1.WaitingForIPAddressReason, "")
		return ctrl.Result{RequeueAfter: pollAfter}, nil
	}
	userData, err := r.bootstrapData(ctx, machine)
	if err != nil {
		return failMachine(om, infrav1.VMProvisionedCondition, err)
	}
	req := cloneRequest{
		Name:           name,
		Pool:           om.Spec.Pool,
		Folder:         oc.Status.FolderID,
		VCPUs:          om.Spec.VCPUs,
		MemoryMiB:      om.Spec.MemoryMiB,
		Labels:         labels,
		Description:    fmt.Sprintf("Cluster API machine %s/%s of cluster %s", machine.Namespace, machine.Name, cluster.Name),
		ScsiController: om.Spec.Scsi(),
		CloudInit: &cloudInit{
			Hostname: machine.Name, InstanceID: "vm", UserData: userData, Networks: nets,
		},
	}
	if !om.Spec.Linked() {
		// Without `linked` the server links the disks it can and copies the others.
		req.Linked = ptr.To(false)
	}
	if om.Spec.DiskSizeGiB > 0 {
		req.Disks = []*uint64{ptr.To(uint64(om.Spec.DiskSizeGiB) << 30)}
	}
	if om.Spec.Network != nil {
		for _, d := range om.Spec.Network.Devices {
			var n *string
			if d.Network != "" {
				n = ptr.To(d.Network)
			}
			req.Nics = append(req.Nics, n)
		}
	}
	// 4. Placement: the node of the Machine's failure domain (zone) with the fewest peers.
	if zone := machine.Spec.FailureDomain; zone != "" {
		nodes, err := s.nodes(ctx)
		if err != nil {
			return failMachine(om, infrav1.VMProvisionedCondition, err)
		}
		peerLabels := map[string]string{naming.ClusterLabel: s.cluster}
		if util.IsControlPlaneMachine(machine) && oc.Spec.SpreadsControlPlane() {
			peerLabels[naming.RoleLabel] = roleControlPlane
		}
		peers, err := s.vms(ctx, peerLabels)
		if err != nil {
			return failMachine(om, infrav1.VMProvisionedCondition, err)
		}
		req.Node = pickNode(nodes, zone, peers)
	}
	task, err = s.clone(ctx, om.Spec.Template, req)
	if orbclient.HasCode(err, orbclient.CodeNameTaken) {
		// Made meanwhile (another reconcile, or someone else): look at it next time.
		return ctrl.Result{RequeueAfter: pollAfter}, nil
	}
	if err != nil {
		return failMachine(om, infrav1.VMProvisionedCondition, fmt.Errorf("clone of %s: %w", om.Spec.Template, err))
	}
	r.startedClone(om.UID, task)
	om.Status.Task = task
	setFalse(om, infrav1.VMProvisionedCondition, infrav1.CloningReason, "task "+task)
	return ctrl.Result{RequeueAfter: pollAfter}, nil
}

// bootstrapData is the Machine's bootstrap data (cloud-config — the VM's cloud-init user-data).
func (r *MachineReconciler) bootstrapData(ctx context.Context, machine *clusterv1.Machine) (string, error) {
	var secret corev1.Secret
	key := client.ObjectKey{Namespace: machine.Namespace, Name: *machine.Spec.Bootstrap.DataSecretName}
	if err := r.Get(ctx, key, &secret); err != nil {
		return "", fmt.Errorf("bootstrap data secret %s: %w", key, err)
	}
	if f := string(secret.Data["format"]); f != "" && f != "cloud-config" {
		return "", fmt.Errorf("bootstrap data secret %s: format %q is not supported (cloud-config only)", key, f)
	}
	v, ok := secret.Data["value"]
	if !ok {
		return "", fmt.Errorf("bootstrap data secret %s has no value", key)
	}
	return string(v), nil
}

// ownVolumes are the VM's disk volumes that are not CSI volumes (csi.orbivisor.io/pv) — the clone's
// disks, deleted with the VM.
func ownVolumes(ctx context.Context, s *session, v *vm) ([]string, error) {
	var out []string
	for _, d := range v.Spec.Disks {
		vol, err := s.Volume(ctx, d.Volume)
		if orbclient.IsNotFound(err) {
			continue
		}
		if err != nil {
			return nil, err
		}
		if vol.Labels[naming.PVLabel] == "" {
			out = append(out, vol.Name)
		}
	}
	return out, nil
}

// reconcileDelete deletes the machine's VM (design §10.3 step 6): out of the endpoint load balancer,
// forced off, CSI volumes (csi.orbivisor.io/pv) detached — they stay —, the VM deleted, then its own
// disk volumes.
func (r *MachineReconciler) reconcileDelete(ctx context.Context, machine *clusterv1.Machine, cluster *clusterv1.Cluster, oc *infrav1.OrbivisorCluster, om *infrav1.OrbivisorMachine) (ctrl.Result, error) {
	log := ctrl.LoggerFrom(ctx)
	setFalse(om, infrav1.ReadyCondition, infrav1.DeletingReason, "")
	if oc == nil {
		log.Info("Leaving the VM behind: the OrbivisorCluster is gone")
		controllerutil.RemoveFinalizer(om, infrav1.MachineFinalizer)
		return ctrl.Result{}, nil
	}
	s, err := r.session(ctx, r.Client, oc, cluster.Name)
	if err != nil {
		return failMachine(om, infrav1.ReadyCondition, err)
	}
	labels := vmLabels(s, machine)
	key := om.Status.VMID
	if key == "" {
		key = vmName(machine)
	}
	v, err := s.vm(ctx, key)
	switch {
	case orbclient.IsNotFound(err):
		v = nil
	case err != nil:
		return failMachine(om, infrav1.ReadyCondition, err)
	case v.Labels[naming.MachineLabel] != labels[naming.MachineLabel]:
		// Someone else's VM of that name: not ours to delete.
		v = nil
	}
	task := om.Status.Task
	if task == "" {
		task = r.cloneTask(om.UID).task
	}
	if v == nil && task != "" {
		// The clone may still make the VM.
		if t, err := s.task(ctx, task); err == nil && t.Status.State != orbclient.TaskSucceeded && t.Status.State != orbclient.TaskFailed {
			return ctrl.Result{RequeueAfter: pollAfter}, nil
		}
		r.forgetClone(om.UID)
		om.Status.Task = ""
		return ctrl.Result{RequeueAfter: pollAfter}, nil
	}
	if v != nil {
		if util.IsControlPlaneMachine(machine) {
			if err := r.syncMembers(ctx, s, oc, v.ID); err != nil {
				return failMachine(om, infrav1.ReadyCondition, fmt.Errorf("endpoint load balancer members: %w", err))
			}
		}
		if v.Status.Phase != phaseStopped {
			if v.Spec.Power != phaseStopped || v.Status.Phase == phaseRunning {
				if _, err := s.action(ctx, v.ID, "stop", true); err != nil && !orbclient.HasCode(err, orbclient.CodeVMBusy) {
					return failMachine(om, infrav1.ReadyCondition, err)
				}
			}
			return ctrl.Result{RequeueAfter: pollAfter}, nil
		}
		if len(om.Status.Volumes) == 0 {
			if om.Status.Volumes, err = ownVolumes(ctx, s, v); err != nil {
				return failMachine(om, infrav1.ReadyCondition, err)
			}
		}
		for _, d := range v.Spec.Disks {
			vol, err := s.Volume(ctx, d.Volume)
			if err != nil && !orbclient.IsNotFound(err) {
				return failMachine(om, infrav1.ReadyCondition, err)
			}
			if err == nil && vol.Labels[naming.PVLabel] != "" {
				if err := s.DetachDisk(ctx, v.ID, vol.ID); err != nil {
					return failMachine(om, infrav1.ReadyCondition, fmt.Errorf("detaching %s: %w", vol.Name, err))
				}
			}
		}
		if err := s.deleteVM(ctx, v.ID); err != nil {
			return failMachine(om, infrav1.ReadyCondition, err)
		}
	}
	for _, name := range om.Status.Volumes {
		vol, err := s.Volume(ctx, name)
		if orbclient.IsNotFound(err) {
			continue
		}
		if err != nil {
			return failMachine(om, infrav1.ReadyCondition, err)
		}
		if vol.Labels[naming.PVLabel] != "" || vol.Labels[naming.ClusterLabel] != s.cluster {
			continue
		}
		if err := s.DeleteVolume(ctx, vol.ID); err != nil {
			return failMachine(om, infrav1.ReadyCondition, fmt.Errorf("deleting volume %s: %w", vol.Name, err))
		}
	}
	if err := releaseClaims(ctx, r.Client, om); err != nil {
		return ctrl.Result{}, err
	}
	controllerutil.RemoveFinalizer(om, infrav1.MachineFinalizer)
	return ctrl.Result{}, nil
}
