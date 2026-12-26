//! Rules of the Windows Filtering Platform, which the Windows Firewall is also built on, that keep
//! the sandbox users off the network.
//!
//! The rules stay when the computer restarts, and do not depend on the firewall being turned on.
//! They name the users, so they apply to nobody else. Commands may still talk to programs on the
//! same computer at the ports that Windows hands out by itself, which tests often use, and Pony's
//! proxy too. Services such as databases listen on lower ports, and stay out of reach.
//!
//! One gap is left: Windows looks up names in a service of its own, which asks the name server for
//! everyone. Rules cannot tell for whom it asks, so a command can put a little data into a name.

use std::{
    ffi::c_void,
    io,
    ptr::{null, null_mut},
};

use windows_sys::{
    Win32::{
        Foundation::{
            FWP_E_ALREADY_EXISTS, FWP_E_FILTER_NOT_FOUND, FWP_E_IN_USE, FWP_E_PROVIDER_NOT_FOUND,
            FWP_E_SUBLAYER_NOT_FOUND, HANDLE,
        },
        NetworkManagement::WindowsFilteringPlatform::*,
        Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        },
    },
    core::GUID,
};

use super::{Local, check, reader, wide};

const PROVIDER: GUID = GUID::from_u128(0x7e1d7a3e_52c1_4b0a_9d0c_61f0a5c3b100);
const SUBLAYER: GUID = GUID::from_u128(0x7e1d7a3e_52c1_4b0a_9d0c_61f0a5c3b101);
/// The first of the ports that Windows hands out by itself. The range ends with the last port.
pub const FIRST_DYNAMIC_PORT: u16 = 49152;
const AUTHN_DEFAULT: u32 = u32::MAX;
const ICMP: u8 = 1;
const ICMP_V6: u8 = 58;

#[derive(Clone, Copy)]
enum Condition {
    Protocol(u8),
    LoopbackV4,
    LoopbackV6,
    DynamicPort,
}

struct Rule {
    layer: GUID,
    allow: bool,
    conditions: &'static [Condition],
}

const fn rule(layer: GUID, allow: bool, conditions: &'static [Condition]) -> Rule {
    Rule {
        layer,
        allow,
        conditions,
    }
}

pub const COUNT: usize = 10;

/// An allowing rule wins over a blocking one here, but not over the rules of anyone else.
const RULES: [Rule; COUNT] = {
    use Condition::*;
    [
        rule(FWPM_LAYER_ALE_AUTH_CONNECT_V4, false, &[]),
        rule(FWPM_LAYER_ALE_AUTH_CONNECT_V6, false, &[]),
        rule(
            FWPM_LAYER_ALE_AUTH_CONNECT_V4,
            true,
            &[LoopbackV4, DynamicPort],
        ),
        rule(
            FWPM_LAYER_ALE_AUTH_CONNECT_V6,
            true,
            &[LoopbackV6, DynamicPort],
        ),
        rule(FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4, false, &[]),
        rule(FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6, false, &[]),
        rule(FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4, true, &[LoopbackV4]),
        rule(FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6, true, &[LoopbackV6]),
        rule(
            FWPM_LAYER_ALE_RESOURCE_ASSIGNMENT_V4,
            false,
            &[Protocol(ICMP)],
        ),
        rule(
            FWPM_LAYER_ALE_RESOURCE_ASSIGNMENT_V6,
            false,
            &[Protocol(ICMP_V6)],
        ),
    ]
};

/// Each user of the computer who sets Pony up has rules of their own.
fn key(user: &str, index: usize) -> GUID {
    let mut hash = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128;
    for byte in format!("pony rule {index} for {user}").bytes() {
        hash = (hash ^ u128::from(byte)).wrapping_mul((1 << 88) + 0x13b);
    }
    GUID::from_u128(hash)
}

/// An open connection to the filtering platform. Changes that are not finished are taken back when
/// it closes.
struct Engine(HANDLE);

impl Engine {
    fn begin() -> io::Result<Self> {
        let mut engine = Engine(null_mut());
        // SAFETY: `engine` receives a handle that it closes.
        unsafe {
            done(
                FwpmEngineOpen0(null(), AUTHN_DEFAULT, null(), null(), &mut engine.0),
                &[],
            )?;
            done(FwpmTransactionBegin0(engine.0, 0), &[])?;
        }
        Ok(engine)
    }

    fn commit(self) -> io::Result<()> {
        // SAFETY: the handle is open.
        done(unsafe { FwpmTransactionCommit0(self.0) }, &[])
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle is closed only here.
            unsafe { FwpmEngineClose0(self.0) };
        }
    }
}

fn done(code: u32, fine: &[i32]) -> io::Result<()> {
    match code == 0 || fine.contains(&(code as i32)) {
        true => Ok(()),
        false => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// Adds the rules for all sandbox users of a person, given by their identifiers, or replaces the ones
/// from before. The rules are known by the first user.
pub fn add(users: &[&str]) -> io::Result<()> {
    let user = *users.first().ok_or(io::ErrorKind::InvalidInput)?;
    let engine = Engine::begin()?;
    let name = wide("Pony sandbox");
    let about = wide("Keeps the commands that Pony runs off the network");
    let display = || FWPM_DISPLAY_DATA0 {
        name: name.as_ptr().cast_mut(),
        description: about.as_ptr().cast_mut(),
    };
    let mut provider_key = PROVIDER;

    // A command runs with a restricted token. It only matches if the list names one of the
    // identities that restrict it, next to the user.
    let mut list = format!("O:SYG:SYD:(A;;CC;;;{})", reader());
    list.extend(users.iter().map(|user| format!("(A;;CC;;;{user})")));
    let (mut descriptor, mut size) = (null_mut::<c_void>(), 0);
    // SAFETY: the text ends with a zero, and `Local` frees the result.
    check(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(list).as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            &mut size,
        )
    })?;
    let descriptor = Local(descriptor);
    let mut who = FWP_BYTE_BLOB {
        size,
        data: descriptor.0.cast(),
    };
    let mut v4 = FWP_V4_ADDR_AND_MASK {
        addr: 0x7f00_0000,
        mask: 0xff00_0000,
    };
    let mut v6 = FWP_V6_ADDR_AND_MASK {
        addr: std::net::Ipv6Addr::LOCALHOST.octets(),
        prefixLength: 128,
    };
    let port = |port| FWP_VALUE0 {
        r#type: FWP_UINT16,
        Anonymous: FWP_VALUE0_0 { uint16: port },
    };
    let mut ports = FWP_RANGE0 {
        valueLow: port(FIRST_DYNAMIC_PORT),
        valueHigh: port(u16::MAX),
    };

    // SAFETY: everything the structures point to lives until the function returns, and the
    // platform copies it.
    unsafe {
        let provider = FWPM_PROVIDER0 {
            providerKey: PROVIDER,
            displayData: display(),
            flags: FWPM_PROVIDER_FLAG_PERSISTENT,
            ..Default::default()
        };
        let exists = [FWP_E_ALREADY_EXISTS];
        done(FwpmProviderAdd0(engine.0, &provider, null_mut()), &exists)?;
        let sublayer = FWPM_SUBLAYER0 {
            subLayerKey: SUBLAYER,
            displayData: display(),
            flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
            providerKey: &mut provider_key,
            weight: 0x8000,
            ..Default::default()
        };
        done(FwpmSubLayerAdd0(engine.0, &sublayer, null_mut()), &exists)?;

        delete_rules(&engine, user)?;
        for (index, rule) in RULES.iter().enumerate() {
            let mut conditions = vec![condition(
                FWPM_CONDITION_ALE_USER_ID,
                FWP_MATCH_EQUAL,
                FWP_SECURITY_DESCRIPTOR_TYPE,
                FWP_CONDITION_VALUE0_0 { sd: &mut who },
            )];
            for part in rule.conditions {
                conditions.push(match *part {
                    Condition::Protocol(protocol) => condition(
                        FWPM_CONDITION_IP_PROTOCOL,
                        FWP_MATCH_EQUAL,
                        FWP_UINT8,
                        FWP_CONDITION_VALUE0_0 { uint8: protocol },
                    ),
                    Condition::LoopbackV4 => condition(
                        FWPM_CONDITION_IP_REMOTE_ADDRESS,
                        FWP_MATCH_EQUAL,
                        FWP_V4_ADDR_MASK,
                        FWP_CONDITION_VALUE0_0 {
                            v4AddrMask: &mut v4,
                        },
                    ),
                    Condition::LoopbackV6 => condition(
                        FWPM_CONDITION_IP_REMOTE_ADDRESS,
                        FWP_MATCH_EQUAL,
                        FWP_V6_ADDR_MASK,
                        FWP_CONDITION_VALUE0_0 {
                            v6AddrMask: &mut v6,
                        },
                    ),
                    Condition::DynamicPort => condition(
                        FWPM_CONDITION_IP_REMOTE_PORT,
                        FWP_MATCH_RANGE,
                        FWP_RANGE_TYPE,
                        FWP_CONDITION_VALUE0_0 {
                            rangeValue: &mut ports,
                        },
                    ),
                });
            }
            let filter = FWPM_FILTER0 {
                filterKey: key(user, index),
                displayData: display(),
                flags: FWPM_FILTER_FLAG_PERSISTENT,
                providerKey: &mut provider_key,
                layerKey: rule.layer,
                subLayerKey: SUBLAYER,
                weight: FWP_VALUE0 {
                    r#type: FWP_UINT8,
                    Anonymous: FWP_VALUE0_0 {
                        uint8: if rule.allow { 10 } else { 5 },
                    },
                },
                numFilterConditions: conditions.len() as u32,
                filterCondition: conditions.as_mut_ptr(),
                action: FWPM_ACTION0 {
                    r#type: match rule.allow {
                        true => FWP_ACTION_PERMIT,
                        false => FWP_ACTION_BLOCK,
                    },
                    ..Default::default()
                },
                ..Default::default()
            };
            done(
                FwpmFilterAdd0(engine.0, &filter, null_mut(), null_mut()),
                &[],
            )
            .map_err(|error| io::Error::other(format!("rule {index}: {error}")))?;
        }
    }
    engine.commit()
}

fn condition(
    field: GUID,
    how: FWP_MATCH_TYPE,
    kind: FWP_DATA_TYPE,
    value: FWP_CONDITION_VALUE0_0,
) -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: field,
        matchType: how,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: kind,
            Anonymous: value,
        },
    }
}

fn delete_rules(engine: &Engine, user: &str) -> io::Result<()> {
    for index in 0..RULES.len() {
        // SAFETY: the handle is open, and the key lives until the call returns.
        let code = unsafe { FwpmFilterDeleteByKey0(engine.0, &key(user, index)) };
        done(code, &[FWP_E_FILTER_NOT_FOUND])?;
    }
    Ok(())
}

/// Removes the rules that are known by a user.
pub fn remove(user: &str) -> io::Result<()> {
    let engine = Engine::begin()?;
    delete_rules(&engine, user)?;
    // Another user of the computer may still need these two.
    // SAFETY: the handle is open.
    unsafe {
        done(
            FwpmSubLayerDeleteByKey0(engine.0, &SUBLAYER),
            &[FWP_E_SUBLAYER_NOT_FOUND, FWP_E_IN_USE],
        )?;
        done(
            FwpmProviderDeleteByKey0(engine.0, &PROVIDER),
            &[FWP_E_PROVIDER_NOT_FOUND, FWP_E_IN_USE],
        )?;
    }
    engine.commit()
}
