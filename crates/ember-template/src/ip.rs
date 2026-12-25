use std::net::IpAddr;

use ipnet::IpNet;
use minijinja::value::{Value, ValueKind};
use minijinja::{Environment, Error, ErrorKind};

const QUERIES: &str =
    "address, network, netmask, prefix, broadcast, subnet, size, private, public or a number";

pub(crate) fn register(env: &mut Environment<'static>) {
    env.add_filter("ipaddr", |value: Value, query: Option<Value>| {
        filter(&value, query.as_ref(), None)
    });
    env.add_filter("ipv4", |value: Value, query: Option<Value>| {
        filter(&value, query.as_ref(), Some(4))
    });
    env.add_filter("ipv6", |value: Value, query: Option<Value>| {
        filter(&value, query.as_ref(), Some(6))
    });
}

fn filter(value: &Value, query: Option<&Value>, version: Option<u8>) -> Result<Value, Error> {
    if matches!(value.kind(), ValueKind::Seq | ValueKind::Iterable) {
        let mut kept = Vec::new();
        for item in value.try_iter()? {
            let found = single(&item, query, version)?;
            if found.kind() != ValueKind::Bool || found.is_true() {
                kept.push(found);
            }
        }
        return Ok(Value::from(kept));
    }
    single(value, query, version)
}

fn parse(text: &str) -> Option<(IpAddr, IpNet)> {
    if text.contains('/') {
        let net: IpNet = text.parse().ok()?;
        return Some((net.addr(), net));
    }
    let addr: IpAddr = text.parse().ok()?;
    Some((addr, IpNet::from(addr)))
}

fn single(value: &Value, query: Option<&Value>, version: Option<u8>) -> Result<Value, Error> {
    let Some(text) = value.as_str().map(str::trim) else {
        return Ok(Value::from(false));
    };
    let Some((addr, net)) = parse(text) else {
        return Ok(Value::from(false));
    };
    let wanted = match addr {
        IpAddr::V4(_) => 4,
        IpAddr::V6(_) => 6,
    };
    if version.is_some_and(|version| version != wanted) {
        return Ok(Value::from(false));
    }
    let Some(query) = query else {
        return Ok(Value::from(text));
    };
    if let Ok(index) = u128::try_from(query.clone()) {
        return Ok(nth(&net, index).map_or(Value::from(false), |found| {
            Value::from(format!("{found}/{}", net.prefix_len()))
        }));
    }
    let kept = |keep: bool| {
        if keep {
            Value::from(text)
        } else {
            Value::from(false)
        }
    };
    Ok(match query.as_str().unwrap_or_default() {
        "" => Value::from(text),
        "address" => Value::from(addr.to_string()),
        "network" => Value::from(net.network().to_string()),
        "netmask" => Value::from(net.netmask().to_string()),
        "prefix" => Value::from(net.prefix_len()),
        "broadcast" => Value::from(net.broadcast().to_string()),
        "subnet" => Value::from(net.trunc().to_string()),
        "size" => Value::from(size(&net)),
        "private" => kept(private(addr)),
        "public" => kept(public(addr)),
        other => {
            return Err(Error::new(
                ErrorKind::InvalidOperation,
                format!("unknown address query `{other}`; use {QUERIES}"),
            ));
        }
    })
}

fn size(net: &IpNet) -> u128 {
    let bits = u32::from(net.max_prefix_len() - net.prefix_len());
    1u128.checked_shl(bits).unwrap_or(u128::MAX)
}

fn nth(net: &IpNet, index: u128) -> Option<IpAddr> {
    if index >= size(net) {
        return None;
    }
    Some(match net.network() {
        IpAddr::V4(start) => {
            let index = u32::try_from(index).ok()?;
            IpAddr::from(u32::from(start).checked_add(index)?.to_be_bytes())
        }
        IpAddr::V6(start) => IpAddr::from(u128::from(start).checked_add(index)?.to_be_bytes()),
    })
}

fn private(addr: IpAddr) -> bool {
    match addr {
        IpAddr::V4(addr) => addr.is_private(),
        IpAddr::V6(addr) => addr.is_unique_local(),
    }
}

fn public(addr: IpAddr) -> bool {
    let special = match addr {
        IpAddr::V4(addr) => addr.is_link_local() || addr.is_broadcast(),
        IpAddr::V6(addr) => addr.is_unicast_link_local(),
    };
    !(private(addr)
        || special
        || addr.is_loopback()
        || addr.is_multicast()
        || addr.is_unspecified())
}
