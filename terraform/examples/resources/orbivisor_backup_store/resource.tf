# A store in a backup pool whose backups are locked for 30 days (raise it later; lowering it fails the plan)
resource "orbivisor_backup_store" "st" {
  name         = "st"
  backend      = { pool = "backup" }
  immutability = { days = 30 }
}
