# Kernel VXLAN networks without OVN; new networks pick VNIs from 1000-1999.
resource "orbivisor_network_zone" "tenants" {
  name        = "tenants"
  description = "tenant networks"
  backing     = { kind = "vxlan" }
  mtu         = 1450
  tags        = { start = 1000, end = 1999 }
}
