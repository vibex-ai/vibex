#![cfg(not(target_family = "wasm"))]

mod catalog_delta_smoke;
mod direct_smoke;
mod e2e_gateway_harness;
mod e2e_handshake_bisect;
mod e2e_native_probe;
mod local_lan_smoke;
mod pairing_permission_context;
mod pinned_pairing_link_smoke;
mod relay_smoke;
mod same_machine_clients;
mod session_reads_smoke;
