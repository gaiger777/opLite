# Node svc01 reads its sensors from its BMC over Redfish with a read-only account; PSU3 is an empty slot.
resource "orbivisor_node_hardware" "svc01" {
  name = "svc01"
  bmc = {
    kind     = "redfish"
    url      = "https://10.0.9.11"
    user     = "monitor"
    insecure = true
  }
  bmc_password_wo         = var.bmc_password
  bmc_password_wo_version = 1
  ignore                  = ["PSU3"]
}
