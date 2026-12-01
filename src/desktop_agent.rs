//! Desktop assets accepted by the Agent relay.

use std::future::Future;

use sha2::{Digest, Sha256};

pub struct Asset {
    pub filename: &'static str,
    format: Format,
    // v1.4.0 is the first desktop release. Its exact official bytes may be
    // relayed without a signature; later release assets must be signed.
    v1_4_0_sha256: &'static str,
}

enum Format {
    MachO(u32),
    Pe(u16),
}

pub fn asset(target: &str) -> Option<Asset> {
    let (filename, format, v1_4_0_sha256) = match target {
        "aarch64-apple-darwin" => (
            "monitor-agent-aarch64-apple-darwin",
            Format::MachO(0x0100_000c),
            "857e22faff56069593e601fe9877c00c76e919844effd1ae463f64984879f045",
        ),
        "x86_64-apple-darwin" => (
            "monitor-agent-x86_64-apple-darwin",
            Format::MachO(0x0100_0007),
            "75c0e89996a952bc9152d45c0c09a488d722ee109c0ec61e87011d46290cee6c",
        ),
        "aarch64-pc-windows-msvc" => (
            "monitor-agent-aarch64-pc-windows-msvc.exe",
            Format::Pe(0xaa64),
            "649d020a67768d72f356b54ac058a325a50d052f040abb96a6fbe35228f28617",
        ),
        "x86_64-pc-windows-msvc" => (
            "monitor-agent-x86_64-pc-windows-msvc.exe",
            Format::Pe(0x8664),
            "80dde0ff3b5fcaf84465cad979eb6b17a949286a6fdeefd083762a5bf9c3243f",
        ),
        _ => return None,
    };
    Some(Asset { filename, format, v1_4_0_sha256 })
}

impl Asset {
    pub(crate) fn target(&self) -> &'static str {
        self.filename.trim_start_matches("monitor-agent-").trim_end_matches(".exe")
    }

    pub async fn verified_hash(
        &self,
        binary: &[u8],
        verify_signature: impl Future<Output = bool>,
    ) -> Option<String> {
        if !self.built_for(binary) {
            return None;
        }
        let hash = hex::encode(Sha256::digest(binary));
        (hash == self.v1_4_0_sha256 || verify_signature.await).then_some(hash)
    }

    pub(crate) fn built_for(&self, binary: &[u8]) -> bool {
        match self.format {
            Format::MachO(cpu) => {
                binary.starts_with(&0xfeed_facfu32.to_le_bytes())
                    && binary.get(4..8) == Some(cpu.to_le_bytes().as_slice())
            }
            Format::Pe(machine) => {
                if !binary.starts_with(b"MZ") {
                    return false;
                }
                let Some(offset) = binary.get(0x3c..0x40).and_then(|bytes| bytes.try_into().ok()) else {
                    return false;
                };
                let Some(header) = binary.get(u32::from_le_bytes(offset) as usize..) else {
                    return false;
                };
                header.starts_with(b"PE\0\0") && header.get(4..6) == Some(machine.to_le_bytes().as_slice())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn desktop_assets_require_matching_architecture_and_trusted_bytes() {
        let mac = [0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0, 0, 1];
        let mac_arm = asset("aarch64-apple-darwin").unwrap();
        let mac_intel = asset("x86_64-apple-darwin").unwrap();
        assert!(mac_arm.verified_hash(&mac, async { true }).await.is_some());
        assert!(mac_intel.verified_hash(&mac, async { true }).await.is_none());
        assert!(mac_arm.verified_hash(&mac, async { false }).await.is_none());

        let mut pe = [0u8; 70];
        pe[..2].copy_from_slice(b"MZ");
        pe[0x3c] = 64;
        pe[64..].copy_from_slice(b"PE\0\0\x64\x86");
        let windows_x64 = asset("x86_64-pc-windows-msvc").unwrap();
        let windows_arm = asset("aarch64-pc-windows-msvc").unwrap();
        assert!(windows_x64.verified_hash(&pe, async { true }).await.is_some());
        assert!(windows_arm.verified_hash(&pe, async { true }).await.is_none());
        pe[0x3c..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(windows_x64.verified_hash(&pe, async { true }).await.is_none());
    }
}
