resource "orbivisor_ha_check" "storage_link" {
  name       = "storage-link"
  role       = "storage"
  target     = { kind = "link", iface = "bond1" }
  on_fail    = "migrate"
  grace_secs = 30
}

# Several conditions (plan 82): power the node off when its BMC already reports it off, or when both the
# storage bond and the Ceph pool fail on it. Start in observe mode and turn it off once the record looks right.
resource "orbivisor_ha_check" "rack_isolation" {
  name       = "rack-isolation"
  role       = "node"
  on_fail    = "fence"
  grace_secs = 30
  observe    = true
  when = {
    kind = "any"
    of = [
      { kind = "power_off" },
      { kind = "all", of = [{ kind = "link", iface = "bond0" }, { kind = "pool", name = "ceph-rbd" }] },
    ]
  }
}
