# Local OpenBao of the compose stack (security.md §9.8): Transit wraps the
# vault data keys of pnex-server. DEV ONLY: the unseal key and the backend
# token below are public. A real deployment uses the pnex-deploy chart.
ui = false
listener "tcp" {
  address         = "0.0.0.0:8200"
  cluster_address = "0.0.0.0:8201"
  tls_disable     = true
}
api_addr     = "http://openbao:8200"
cluster_addr = "http://openbao:8201"
storage "raft" {
  path    = "/openbao/file"
  node_id = "pnex-openbao"
}
seal "static" {
  current_key_id = "dev"
  current_key    = "file:///etc/openbao/dev-unseal.key"
}
# First start only: mount Transit, create the key, the backend policy and a
# fixed backend token; then OpenBao revokes the root token.
initialize "transit" {
  request "mount" {
    operation = "update"
    path      = "sys/mounts/transit"
    data      = { type = "transit" }
  }
  request "key" {
    operation = "update"
    path      = "transit/keys/pnex"
    data      = { type = "aes256-gcm96" }
  }
}
initialize "backend" {
  request "policy" {
    operation = "update"
    path      = "sys/policies/acl/pnex-backend"
    data = {
      policy = <<EOT
path "transit/encrypt/pnex" { capabilities = ["update"] }
path "transit/decrypt/pnex" { capabilities = ["update"] }
path "transit/keys/pnex" { capabilities = ["read"] }
EOT
    }
  }
  request "ttl" {
    operation = "update"
    path      = "sys/auth/token/tune"
    data      = { max_lease_ttl = "87600h" }
  }
  request "token" {
    operation = "update"
    path      = "auth/token/create-orphan"
    data = {
      id       = "pnex-dev-openbao"
      policies = ["pnex-backend"]
      ttl      = "87600h"
    }
  }
}
