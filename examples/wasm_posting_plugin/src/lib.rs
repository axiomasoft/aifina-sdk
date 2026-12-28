//! Reference dynamic `aifina:sdk/plugin@1.0.0` WASM guest plugin (strictly `#![no_std]`, zero floats).
#![deny(unsafe_code)]
#![cfg(target_arch = "wasm32")]
#![no_std]

extern crate alloc;
extern crate rlibc;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use aifina_sdk_wasm_guest::{
    PluginError, PluginManifestDescriptor, PluginMoney, PluginMovement, PluginPostingDelta,
    extract_json_i64, extract_json_string,
};

#[global_allocator]
static ALLOC: dlmalloc::GlobalDlmalloc = dlmalloc::GlobalDlmalloc;

#[panic_handler]
fn abort(_: &core::panic::PanicInfo<'_>) -> ! {
    core::arch::wasm32::unreachable()
}

#[expect(unsafe_code, reason = "wit-bindgen generates canonical ABI exports")]
mod abi {
    use super::DemoPlugin;

    wit_bindgen::generate!({
        path: "../../contracts/wit/aifina-sdk-plugin-1.0.wit",
        world: "plugin",
        generate_all,
    });

    export!(DemoPlugin);

    #[unsafe(export_name = "cabi_realloc")]
    extern "C" fn cabi_realloc(_: *mut u8, old: usize, align: usize, size: usize) -> *mut u8 {
        if old != 0 || align != 1 {
            core::arch::wasm32::unreachable();
        }
        let mut bytes = alloc::vec::Vec::<u8>::with_capacity(size);
        let ptr = bytes.as_mut_ptr();
        core::mem::forget(bytes);
        ptr
    }
}

struct DemoPlugin;

impl abi::exports::aifina::sdk::plugin_lifecycle::Guest for DemoPlugin {
    fn describe_manifest() -> String {
        PluginManifestDescriptor {
            module_id: String::from("vendor.wasm_bonus_hook"),
            version: String::from("1.0.0"),
            name: String::from("WASM Bonus Hook"),
            description: String::from("Computes exact 5% integer bonus accruals with zero floats"),
            doc_kinds: vec![String::from("enterprise.sales_order")],
            commands: vec![
                String::from("wasm.bonus.ping"),
                String::from("wasm.bonus.spin"),
            ],
            event_topics: vec![String::from("doc.posted")],
        }
        .to_canonical_json()
    }

    fn describe_metadata() -> String {
        String::from(
            "{\"registers\":[{\"key\":\"wasm.bonus_accrual\",\"kind\":\"accumulation\",\"title\":\"WASM Bonus Accrual\"}]}",
        )
    }

    fn handle_command(
        command_key: String,
        _payload_jcs: String,
        _tenant_ctx_jcs: String,
    ) -> Result<String, String> {
        match command_key.as_str() {
            "wasm.bonus.ping" => {
                abi::aifina::sdk::host_callbacks::trace("info", "wasm bonus ping executed");
                Ok(String::from(
                    "{\"ok\":true,\"plugin\":\"vendor.wasm_bonus_hook\"}",
                ))
            }
            "wasm.bonus.spin" => {
                let mut i: u64 = 0;
                loop {
                    i = i.wrapping_add(1);
                    core::hint::black_box(i);
                }
            }
            _ => Err(PluginError::new(
                "aifina.wasm.command_not_found",
                "unknown wasm demo command",
            )
            .to_canonical_json()),
        }
    }

    fn on_event(_event_envelope_jcs: String, _tenant_ctx_jcs: String) -> Result<(), String> {
        Ok(())
    }
}

impl abi::exports::aifina::sdk::posting_hook::Guest for DemoPlugin {
    fn before_post(doc_jcs: String, _ctx_jcs: String) -> Result<(), String> {
        if let Some(total) = extract_json_i64(&doc_jcs, "totalMinor")
            && total < 0
        {
            return Err(PluginError::new(
                "aifina.wasm.negative_total",
                "negative total forbidden by wasm hook",
            )
            .to_canonical_json());
        }
        Ok(())
    }

    fn build_movements(doc_jcs: String, _ctx_jcs: String) -> Result<String, String> {
        let total_minor = extract_json_i64(&doc_jcs, "totalMinor").unwrap_or(10_000);
        let currency =
            extract_json_string(&doc_jcs, "currency").unwrap_or_else(|| String::from("RUB"));
        let bonus_minor = total_minor / 20;
        let delta = PluginPostingDelta {
            movements: vec![PluginMovement {
                register_key: String::from("wasm.bonus_accrual"),
                record_kind: String::from("receipt"),
                amount: PluginMoney::new(bonus_minor, currency),
                qty_micro: 1_000_000,
                dimensions_jcs: String::from("{\"source\":\"wasm_plugin\"}"),
            }],
            ledger_lines: Vec::new(),
        };
        Ok(delta.to_canonical_json())
    }

    fn after_post(_doc_jcs: String, _ctx_jcs: String) -> Result<(), String> {
        Ok(())
    }

    fn before_unpost(_doc_jcs: String, _ctx_jcs: String) -> Result<(), String> {
        Ok(())
    }

    fn validate_document(_doc_jcs: String, _ctx_jcs: String) -> Result<String, String> {
        Ok(String::from("{\"valid\":true}"))
    }
}
