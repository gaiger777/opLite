package controller

import (
	"context"
	"fmt"
	"net/http"
	"net/url"
	"strings"

	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// The parts of the Orbivisor API only the provider uses (TestProviderMatchesTheOpenAPI checks the
// paths and fields against the server's OpenAPI document). The shared calls are orbclient's.

// VM phases.
const (
	phaseRunning  = "running"
	phaseStopped  = "stopped"
	phaseStarting = "starting"
	phaseFailed   = "failed"
)

// vm is the part of a VM the provider reads.
type vm struct {
	ID     string            `json:"id"`
	Name   string            `json:"name"`
	Labels map[string]string `json:"labels,omitempty"`
	Spec   struct {
		Disks     []orbclient.Disk `json:"disks,omitempty"`
		Nics      []nic            `json:"nics,omitempty"`
		CloudInit *struct {
			Networks []cloudInitNet `json:"networks,omitempty"`
		} `json:"cloud_init,omitempty"`
		Power string  `json:"power,omitempty"`
		Node  *string `json:"node,omitempty"`
	} `json:"spec"`
	Status struct {
		Phase string  `json:"phase"`
		Node  *string `json:"node,omitempty"`
	} `json:"status"`
}

// nic is one VM NIC.
type nic struct {
	Network string   `json:"network"`
	MAC     *string  `json:"mac,omitempty"`
	IPs     []string `json:"ips,omitempty"`
}

// cloneRequest is POST /vms/{template}/clone.
type cloneRequest struct {
	Name           string            `json:"name"`
	Linked         *bool             `json:"linked,omitempty"`
	Pool           string            `json:"pool,omitempty"`
	Node           string            `json:"node,omitempty"`
	Folder         string            `json:"folder,omitempty"`
	VCPUs          int32             `json:"vcpus,omitempty"`
	MemoryMiB      int32             `json:"memory_mib,omitempty"`
	Nics           []*string         `json:"nics,omitempty"`
	Disks          []*uint64         `json:"disks,omitempty"`
	Labels         map[string]string `json:"labels,omitempty"`
	Description    string            `json:"description,omitempty"`
	ScsiController bool              `json:"scsi_controller,omitempty"`
	CloudInit      *cloudInit        `json:"cloud_init,omitempty"`
	Start          bool              `json:"start,omitempty"`
}

// cloudInit is the part of CloudInit a machine sets.
type cloudInit struct {
	Hostname   string         `json:"hostname,omitempty"`
	UserData   string         `json:"user_data,omitempty"`
	InstanceID string         `json:"instance_id,omitempty"`
	Networks   []cloudInitNet `json:"networks,omitempty"`
}

// cloudInitNet is one NIC's address setting ({} is IPv4 DHCP).
type cloudInitNet struct {
	IPv4 *ipConfig `json:"ipv4,omitempty"`
	IPv6 *ipConfig `json:"ipv6,omitempty"`
}

// ipConfig is dhcp or static.
type ipConfig struct {
	Mode    string `json:"mode"`
	Address string `json:"address,omitempty"`
	Gateway string `json:"gateway,omitempty"`
}

// node is an Orbivisor node.
type node struct {
	ID     string            `json:"id"`
	Name   string            `json:"name"`
	Labels map[string]string `json:"labels,omitempty"`
	Spec   struct {
		Witness     bool `json:"witness,omitempty"`
		Maintenance bool `json:"maintenance,omitempty"`
	} `json:"spec"`
}

// folder is a folder.
type folder struct {
	ID   string `json:"id"`
	Spec struct {
		Name   string `json:"name"`
		Kind   string `json:"kind"`
		Parent string `json:"parent,omitempty"`
	} `json:"spec"`
}

// loadBalancer is a load balancer (also the POST /load-balancers body, without id).
type loadBalancer struct {
	ID     string            `json:"id,omitempty"`
	Name   string            `json:"name"`
	Labels map[string]string `json:"labels,omitempty"`
	Spec   lbSpec            `json:"spec"`
}

type lbSpec struct {
	// Folder is the network folder id ("" = the root of the network tree).
	Folder    string       `json:"folder,omitempty"`
	Network   string       `json:"network"`
	VIP       string       `json:"vip,omitempty"`
	External  *lbExternal  `json:"external,omitempty"`
	Listeners []lbListener `json:"listeners"`
}

type lbExternal struct {
	Network string `json:"network"`
	IP      string `json:"ip,omitempty"`
}

type lbListener struct {
	Protocol string     `json:"protocol"`
	Port     int32      `json:"port"`
	Members  []lbMember `json:"members,omitempty"`
	Health   *lbHealth  `json:"health,omitempty"`
}

type lbMember struct {
	VM   string `json:"vm,omitempty"`
	MAC  string `json:"mac,omitempty"`
	Port int32  `json:"port"`
}

// lbHealth is a TCP health check with the server's defaults.
type lbHealth struct {
	IntervalSecs int `json:"interval_secs,omitempty"`
}

// lbPatch is PATCH /load-balancers/{key} (listeners whole).
type lbPatch struct {
	Listeners []lbListener `json:"listeners"`
}

// guestInfo is GET /vms/{key}/guest.
type guestInfo struct {
	State string `json:"state"`
	Info  *struct {
		Interfaces []struct {
			Name      string `json:"name"`
			Addresses []struct {
				IP     string `json:"ip"`
				Prefix int    `json:"prefix"`
			} `json:"addresses,omitempty"`
		} `json:"interfaces,omitempty"`
	} `json:"info,omitempty"`
}

type items[T any] struct {
	Items []T `json:"items"`
}

func seg(s string) string { return url.PathEscape(s) }

// api is the provider's calls on one Orbivisor cluster.
type api struct {
	*orbclient.Client
}

func (a api) vm(ctx context.Context, key string) (*vm, error) {
	var v vm
	if err := a.Get(ctx, "/vms/"+seg(key), nil, &v); err != nil {
		return nil, err
	}
	return &v, nil
}

func (a api) vms(ctx context.Context, labels map[string]string) ([]vm, error) {
	var l items[vm]
	err := a.Get(ctx, "/vms", orbclient.LabelQuery(labels), &l)
	return l.Items, err
}

// clone starts the clone Task and returns its id.
func (a api) clone(ctx context.Context, template string, req cloneRequest) (string, error) {
	var t orbclient.Task
	if err := a.Send(ctx, http.MethodPost, "/vms/"+seg(template)+"/clone", req, &t); err != nil {
		return "", err
	}
	return t.ID, nil
}

// task reads a Task.
func (a api) task(ctx context.Context, id string) (*orbclient.Task, error) {
	var t orbclient.Task
	if err := a.Get(ctx, "/tasks/"+seg(id), nil, &t); err != nil {
		return nil, err
	}
	return &t, nil
}

// action starts a VM action (start, stop) and returns its Task id ("" when there is none).
func (a api) action(ctx context.Context, id, action string, force bool) (string, error) {
	path := "/vms/" + seg(id) + "/actions/" + action
	if force {
		path += "?mode=force"
	}
	var t orbclient.Task
	if err := a.Send(ctx, http.MethodPost, path, nil, &t); err != nil {
		return "", err
	}
	return t.ID, nil
}

// deleteVM deletes a stopped VM (its disk volumes stay).
func (a api) deleteVM(ctx context.Context, id string) error {
	err := a.Send(ctx, http.MethodDelete, "/vms/"+seg(id), nil, nil)
	if orbclient.IsNotFound(err) {
		return nil
	}
	return err
}

func (a api) guest(ctx context.Context, id string) (*guestInfo, error) {
	var g guestInfo
	if err := a.Get(ctx, "/vms/"+seg(id)+"/guest", nil, &g); err != nil {
		return nil, err
	}
	return &g, nil
}

func (a api) nodes(ctx context.Context) ([]node, error) {
	var l items[node]
	err := a.Get(ctx, "/nodes", nil, &l)
	return l.Items, err
}

func (a api) folders(ctx context.Context) ([]folder, error) {
	var l items[folder]
	err := a.Get(ctx, "/folders", url.Values{"kind": {"vm"}}, &l)
	return l.Items, err
}

// folderID resolves a VM folder path (/k8s/prod), making the missing folders; made reports that the
// last one was made.
func (a api) folderID(ctx context.Context, path string) (id string, made bool, err error) {
	all, err := a.folders(ctx)
	if err != nil {
		return "", false, err
	}
	parent := ""
	for _, name := range strings.Split(strings.Trim(path, "/"), "/") {
		found := ""
		for _, f := range all {
			// A VM folder or a workspace (plan 102: servers turn VM folders into workspaces and make a
			// workspace for kind "vm").
			vmish := f.Spec.Kind == "vm" || f.Spec.Kind == "workspace"
			if vmish && f.Spec.Parent == parent && strings.EqualFold(f.Spec.Name, name) {
				found = f.ID
			}
		}
		made = found == ""
		if made {
			body := map[string]string{"name": name, "kind": "vm"}
			if parent != "" {
				body["parent"] = parent
			}
			var f folder
			if err := a.Send(ctx, http.MethodPost, "/folders", body, &f); err != nil {
				return "", false, fmt.Errorf("making folder %s: %w", name, err)
			}
			found = f.ID
		}
		parent = found
	}
	return parent, made, nil
}

func (a api) deleteFolder(ctx context.Context, id string) error {
	err := a.Send(ctx, http.MethodDelete, "/folders/"+seg(id), nil, nil)
	if orbclient.IsNotFound(err) {
		return nil
	}
	return err
}

func (a api) loadBalancer(ctx context.Context, key string) (*loadBalancer, error) {
	var lb loadBalancer
	if err := a.Get(ctx, "/load-balancers/"+seg(key), nil, &lb); err != nil {
		return nil, err
	}
	return &lb, nil
}

func (a api) createLoadBalancer(ctx context.Context, lb loadBalancer) (*loadBalancer, error) {
	var out loadBalancer
	if err := a.Send(ctx, http.MethodPost, "/load-balancers", lb, &out); err != nil {
		return nil, err
	}
	return &out, nil
}

func (a api) patchLoadBalancer(ctx context.Context, id string, p lbPatch) error {
	return a.Send(ctx, http.MethodPatch, "/load-balancers/"+seg(id), p, nil)
}

func (a api) deleteLoadBalancer(ctx context.Context, id string) error {
	err := a.Send(ctx, http.MethodDelete, "/load-balancers/"+seg(id), nil, nil)
	if orbclient.IsNotFound(err) {
		return nil
	}
	return err
}
