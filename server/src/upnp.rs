//! The router's port forwarding, as `UPnP`'s Internet Gateway Device offers it: finding the
//! router, asking its public address, and opening and closing a port, which is all
//! `port_map` asks of it. Spoken over the standard library's sockets: a search sent to SSDP's
//! multicast address finds the router, and HTTP/1.1 carries its description and the SOAP
//! commands.
//!
//! Only as much of each is understood as routers use: XML is read by finding elements by
//! name, not parsed whole, and HTTP only as one request on a connection then closed.

use std::fmt::{self, Write as _};
use std::io::{self, BufRead, BufReader, Read, Write as _};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

/// Where routers listen for searches.
const SSDP: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(239, 255, 255, 250)), 1900);
/// The devices searched for: a router, by either version of the standard. One of the second
/// should answer a search for the first too, and not every one does.
const DEVICES: [&str; 2] = [
    "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
    "urn:schemas-upnp-org:device:InternetGatewayDevice:2",
];
/// The services that forward ports, the most wanted first: a router has one for its kind of
/// connection to the internet.
const SERVICES: [&str; 3] = [
    "urn:schemas-upnp-org:service:WANIPConnection:2",
    "urn:schemas-upnp-org:service:WANIPConnection:1",
    "urn:schemas-upnp-org:service:WANPPPConnection:1",
];
/// How long connecting to the router, or each read or write of an exchange with it, may take.
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
/// How long reading a whole answer may take: each read's timeout alone would let a host on the
/// network that sends a byte now and then hold the server's asking for hours.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// The most of an answer read: a router's description is a few kilobytes.
const LONGEST_ANSWER: u64 = 1 << 20;
/// The error code of a router that opens ports only for good, never for a while.
pub const ONLY_PERMANENT_LEASES: u16 = 725;

/// A router's port-forwarding service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gateway {
    /// Where the service takes its commands.
    control: Url,
    /// The service's kind, which each command names.
    service: &'static str,
}

/// Why the router could not be asked something, or what it answered instead.
#[derive(Debug)]
pub enum Error {
    /// It could not be reached, or stopped answering.
    Io(io::Error),
    /// It answered with an HTTP status other than success, and gave no reason of `UPnP`'s.
    Status(u16),
    /// It refused, with `UPnP`'s code for why and its own words.
    Refused { code: u16, description: String },
    /// What it answered could not be read, for the reason given.
    Unreadable(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "it could not be reached ({error})"),
            Self::Status(status) => write!(f, "it answered with HTTP status {status}"),
            Self::Refused { code, description } => match known_reason(*code) {
                Some(reason) => write!(f, "{reason} (error {code})"),
                None if description.is_empty() => write!(f, "error {code}"),
                None => write!(f, "{description} (error {code})"),
            },
            Self::Unreadable(why) => write!(f, "its answer could not be read: {why}"),
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// What `UPnP`'s commonest refusals mean, in the user's words: routers' own words are terse.
const fn known_reason(code: u16) -> Option<&'static str> {
    match code {
        606 => Some("it does not let programs open ports"),
        718 => Some("another device on your network already has that port"),
        728 => Some("it has no room for another open port"),
        _ => None,
    }
}

/// Finds the router of the network this machine is at `bind` on, waiting `timeout` at most
/// for one to answer.
///
/// # Errors
/// Fails if no router answers in time, or none that answers forwards ports.
pub fn search(bind: Ipv4Addr, timeout: Duration) -> Result<Gateway, Error> {
    search_at(SSDP, bind, timeout)
}

/// As `search`, sending the search to `target`.
fn search_at(target: SocketAddr, bind: Ipv4Addr, timeout: Duration) -> Result<Gateway, Error> {
    let socket = UdpSocket::bind((bind, 0))?;
    for device in DEVICES {
        socket.send_to(search_message(target, device).as_bytes(), target)?;
    }
    let deadline = Instant::now() + timeout;
    let mut buffer = [0_u8; 2048];
    // A router answers each search, so the same description would be asked for twice.
    let mut tried: Vec<String> = Vec::new();
    let mut failure = None;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(failure.unwrap_or_else(|| io::Error::from(io::ErrorKind::TimedOut).into()));
        }
        socket.set_read_timeout(Some(left))?;
        let length = match socket.recv(&mut buffer) {
            Ok(length) => length,
            // The wait's end, which the loop sees; or, on Windows, a machine that refused an
            // earlier datagram, which says nothing of the router.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::ConnectionReset
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let answer = String::from_utf8_lossy(buffer.get(..length).unwrap_or_default());
        let Some(location) = header(&answer, "location") else {
            continue;
        };
        if tried.iter().any(|seen| seen == location) {
            continue;
        }
        tried.push(location.to_owned());
        match Gateway::described_at(location) {
            Ok(gateway) => return Ok(gateway),
            Err(error) => failure = Some(error),
        }
    }
}

/// SSDP's search for `device`, sent to `target`.
fn search_message(target: SocketAddr, device: &str) -> String {
    format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: {target}\r\nST: {device}\r\nMAN: \"ssdp:discover\"\r\n\
         MX: 2\r\n\r\n"
    )
}

/// The value of the header `name`, of any case, in an HTTP-like message's head.
fn header<'a>(message: &'a str, name: &str) -> Option<&'a str> {
    message.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

impl Gateway {
    /// The port-forwarding service of the router described at `location`.
    fn described_at(location: &str) -> Result<Self, Error> {
        let url = Url::parse(location).ok_or(Error::Unreadable("its address"))?;
        let (status, description) = exchange(&url, "GET", &[], "")?;
        if status != 200 {
            return Err(Error::Status(status));
        }
        Self::from_description(&url, &description)
            .ok_or(Error::Unreadable("it offers no port forwarding"))
    }

    /// The port-forwarding service in a router's `description`, which was read at `location`.
    fn from_description(location: &Url, description: &str) -> Option<Self> {
        // Relative addresses are from the description's own, unless it names another base.
        let base = element(description, "URLBase")
            .and_then(|base| Url::parse(&unescape(base)))
            .unwrap_or_else(|| location.clone());
        let offered: Vec<(&str, &str)> = elements(description, "service")
            .filter_map(|service| {
                let kind = element(service, "serviceType")?.trim();
                let control = element(service, "controlURL")?.trim();
                Some((kind, control))
            })
            .collect();
        SERVICES.into_iter().find_map(|wanted| {
            let &(_, control) = offered.iter().find(|&&(kind, _)| kind == wanted)?;
            Some(Self {
                control: base.join(&unescape(control))?,
                service: wanted,
            })
        })
    }

    /// The router's address on the internet.
    ///
    /// # Errors
    /// Fails if the router cannot be asked, or does not say.
    pub fn external_ip(&self) -> Result<IpAddr, Error> {
        let answer = self.command("GetExternalIPAddress", &[])?;
        element(&answer, "NewExternalIPAddress")
            .and_then(|address| address.trim().parse().ok())
            .ok_or(Error::Unreadable("it gave no public address"))
    }

    /// Has the router send UDP `port` to `local`, for `lease` seconds or, for 0, for good.
    ///
    /// # Errors
    /// Fails if the router cannot be asked, or refuses.
    pub fn add_port(
        &self,
        port: u16,
        local: SocketAddrV4,
        lease: u32,
        description: &str,
    ) -> Result<(), Error> {
        self.command(
            "AddPortMapping",
            &[
                ("NewRemoteHost", String::new()),
                ("NewExternalPort", port.to_string()),
                ("NewProtocol", "UDP".to_owned()),
                ("NewInternalPort", local.port().to_string()),
                ("NewInternalClient", local.ip().to_string()),
                ("NewEnabled", "1".to_owned()),
                ("NewPortMappingDescription", description.to_owned()),
                ("NewLeaseDuration", lease.to_string()),
            ],
        )
        .map(drop)
    }

    /// Has the router stop sending UDP `port` anywhere.
    ///
    /// # Errors
    /// Fails if the router cannot be asked, or refuses.
    pub fn remove_port(&self, port: u16) -> Result<(), Error> {
        self.command(
            "DeletePortMapping",
            &[
                ("NewRemoteHost", String::new()),
                ("NewExternalPort", port.to_string()),
                ("NewProtocol", "UDP".to_owned()),
            ],
        )
        .map(drop)
    }

    /// Sends the router the command `action` with its `arguments`, returning its answer.
    fn command(&self, action: &str, arguments: &[(&str, String)]) -> Result<String, Error> {
        let named = format!("\"{}#{action}\"", self.service);
        let headers = [
            ("Content-Type", "text/xml; charset=\"utf-8\""),
            ("SOAPAction", named.as_str()),
        ];
        let body = soap_body(self.service, action, arguments);
        let (status, answer) = exchange(&self.control, "POST", &headers, &body)?;
        if status == 200 {
            return Ok(answer);
        }
        match element(&answer, "errorCode").and_then(|code| code.trim().parse().ok()) {
            Some(code) => Err(Error::Refused {
                code,
                description: element(&answer, "errorDescription")
                    .map_or_default(|words| unescape(words.trim())),
            }),
            None => Err(Error::Status(status)),
        }
    }
}

/// A SOAP request for `action` of `service`, with its arguments in order.
fn soap_body(service: &str, action: &str, arguments: &[(&str, String)]) -> String {
    let mut body = format!(
        "<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
         <u:{action} xmlns:u=\"{service}\">"
    );
    for (name, value) in arguments {
        // Writing to a String cannot fail.
        let _ = write!(body, "<{name}>{}</{name}>", escape(value));
    }
    let _ = write!(body, "</u:{action}></s:Body></s:Envelope>\r\n");
    body
}

/// An `http://` address, as a router gives one.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Url {
    /// The host and port, as HTTP's `Host` header names them.
    authority: String,
    /// From the first slash on, with any query.
    path: String,
}

impl Url {
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let scheme = text.get(..7)?;
        let rest = text.get(7..)?;
        if !scheme.eq_ignore_ascii_case("http://") {
            return None;
        }
        let (authority, path) = match rest.find('/') {
            Some(slash) => (rest.get(..slash)?, rest.get(slash..)?),
            None => (rest, "/"),
        };
        (!authority.is_empty()).then(|| Self {
            authority: authority.to_owned(),
            path: path.to_owned(),
        })
    }

    /// `reference` read from where this address is: whole, from the host's root, or beside
    /// what this one names.
    fn join(&self, reference: &str) -> Option<Self> {
        let reference = reference.trim();
        if let Some(whole) = Self::parse(reference) {
            return Some(whole);
        }
        let path = if reference.starts_with('/') {
            reference.to_owned()
        } else {
            let file = self.path.split('?').next().unwrap_or_default();
            let folder = file.rfind('/').and_then(|slash| file.get(..=slash))?;
            format!("{folder}{reference}")
        };
        Some(Self {
            authority: self.authority.clone(),
            path,
        })
    }

    /// Where to connect: the host, at HTTP's port 80 if the address names none.
    fn address(&self) -> io::Result<SocketAddr> {
        let names_port = self.authority.rsplit_once(':').is_some_and(|(host, port)| {
            !port.is_empty()
                && port.bytes().all(|byte| byte.is_ascii_digit())
                && (!host.contains(':') || host.ends_with(']'))
        });
        let with_port = if names_port {
            self.authority.clone()
        } else {
            format!("{}:80", self.authority)
        };
        with_port
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the router's name is unknown"))
    }
}

/// Sends one HTTP request, `body` after `headers`, and returns the answer's status and body.
fn exchange(
    url: &Url,
    method: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Result<(u16, String), Error> {
    let mut stream = TcpStream::connect_timeout(&url.address()?, HTTP_TIMEOUT)?;
    stream.set_read_timeout(Some(HTTP_TIMEOUT))?;
    stream.set_write_timeout(Some(HTTP_TIMEOUT))?;
    let mut request = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
        url.path, url.authority
    );
    if method == "POST" {
        let _ = write!(request, "Content-Length: {}\r\n", body.len());
    }
    for (name, value) in headers {
        let _ = write!(request, "{name}: {value}\r\n");
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes())?;
    let deadline = Instant::now() + ANSWER_TIMEOUT;
    let stream = Deadlined { stream, deadline };
    read_answer(BufReader::new(stream.take(LONGEST_ANSWER)))
}

/// A connection read until `deadline` at most, however the bytes trickle in.
struct Deadlined {
    stream: TcpStream,
    deadline: Instant,
}

impl Read for Deadlined {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left.min(HTTP_TIMEOUT)))?;
        // A read's timeout is WouldBlock on Unix and TimedOut on Windows: one kind for both.
        self.stream.read(buffer).map_err(|error| {
            if error.kind() == io::ErrorKind::WouldBlock {
                io::ErrorKind::TimedOut.into()
            } else {
                error
            }
        })
    }
}

/// An HTTP answer's status and body, its body as long as the head says or else to the end.
fn read_answer(mut reader: impl BufRead) -> Result<(u16, String), Error> {
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let status = line
        .split_whitespace()
        .nth(1)
        .and_then(|status| status.parse().ok())
        .ok_or(Error::Unreadable("no HTTP status"))?;
    let mut length = None;
    let mut chunked = false;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some(value) = header(&line, "content-length") {
            length = value.parse::<u64>().ok();
        } else if let Some(value) = header(&line, "transfer-encoding") {
            chunked = value.eq_ignore_ascii_case("chunked");
        }
    }
    let mut body = Vec::new();
    if chunked {
        read_chunks(&mut reader, &mut body)?;
    } else if let Some(length) = length {
        reader.take(length).read_to_end(&mut body)?;
    } else {
        reader.read_to_end(&mut body)?;
    }
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

/// A body sent in chunks, each after its length in hexadecimal, until one of length 0.
fn read_chunks(reader: &mut impl BufRead, body: &mut Vec<u8>) -> Result<(), Error> {
    let mut line = String::new();
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        let size = line.split(';').next().unwrap_or_default().trim();
        let size = u64::from_str_radix(size, 16).map_err(|_| Error::Unreadable("a bad chunk"))?;
        if size == 0 {
            return Ok(());
        }
        reader.by_ref().take(size).read_to_end(body)?;
        // The line's end after each chunk.
        line.clear();
        reader.read_line(&mut line)?;
    }
}

/// The contents of each element named `name`, under any namespace prefix, in order. An
/// element of the same name inside one is not looked for: routers nest none.
fn elements<'a>(xml: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    let mut rest = xml;
    std::iter::from_fn(move || {
        loop {
            let after = rest.get(rest.find('<')? + 1..)?;
            let tag_end = after.find('>')?;
            let tag = after.get(..tag_end)?;
            let inside = after.get(tag_end + 1..)?;
            rest = inside;
            let opens = !(tag.starts_with(['/', '?', '!']) || tag.ends_with('/'));
            let tag_name = tag.split_ascii_whitespace().next().unwrap_or_default();
            if !opens || local_name(tag_name) != name {
                continue;
            }
            let mut searched = 0;
            loop {
                let close = searched + inside.get(searched..)?.find("</")?;
                let after_close = inside.get(close + 2..)?;
                let close_end = after_close.find('>')?;
                if local_name(after_close.get(..close_end)?.trim()) == name {
                    rest = after_close.get(close_end + 1..)?;
                    return inside.get(..close);
                }
                searched = close + 2;
            }
        }
    })
}

/// The first element named `name`, as `elements` finds it.
fn element<'a>(xml: &'a str, name: &'a str) -> Option<&'a str> {
    elements(xml, name).next()
}

/// A tag's name without its namespace prefix.
fn local_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

/// Reads an answer as the parts above do, for its fuzz target (`fuzz/`) and nothing else.
#[cfg(fuzzing)]
pub fn fuzz_read_answer(answer: &[u8]) {
    if let Ok((_, body)) = read_answer(answer) {
        for service in elements(&body, "service") {
            let _ = element(service, "controlURL").map(unescape);
        }
    }
}

/// Text as XML holds it, its five escapes turned back into what they stand for.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Text as XML holds it.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// A router on this machine's loopback address, for tests: it answers searches, describes
/// itself, and keeps the ports it is asked to open.
#[cfg(test)]
pub mod fake_router {
    use super::{element, header, search_at};
    use std::io::{BufRead, BufReader, Write as _};
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::thread;
    use std::time::Duration;

    /// What the router has been asked, and how it answers.
    #[derive(Debug, Default)]
    pub struct Record {
        /// The SOAP actions asked for, in order, with the lease each port was asked for.
        pub actions: Vec<String>,
        /// The ports open now, and where each goes.
        pub open: Vec<(u16, String)>,
        /// Whether it refuses leases, as a router that opens ports only for good does.
        pub only_permanent: bool,
    }

    /// A description in the form of miniupnpd's, which most home routers run, cut to what
    /// matters: the port-forwarding service sits in a device inside a device.
    pub const DESCRIPTION: &str = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0"><specVersion><major>1</major><minor>1</minor></specVersion>
<device><deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1</deviceType>
<serviceList><service><serviceType>urn:schemas-upnp-org:service:Layer3Forwarding:1</serviceType>
<controlURL>/ctl/L3F</controlURL></service></serviceList>
<deviceList><device><deviceType>urn:schemas-upnp-org:device:WANDevice:1</deviceType>
<deviceList><device><deviceType>urn:schemas-upnp-org:device:WANConnectionDevice:1</deviceType>
<serviceList><service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
<serviceId>urn:upnp-org:serviceId:WANIPConn1</serviceId><controlURL>/ctl/IPConn</controlURL>
<eventSubURL>/evt/IPConn</eventSubURL><SCPDURL>/WANIPCn.xml</SCPDURL></service></serviceList>
</device></deviceList></device></deviceList></device></root>"#;

    /// The router's address on the internet, as it gives it.
    pub const PUBLIC: &str = "203.0.113.7";

    /// Starts a router; `find` finds it at the address returned.
    ///
    /// # Errors
    /// Fails if it cannot listen on the loopback address.
    pub fn start(record: Arc<Mutex<Record>>) -> std::io::Result<SocketAddr> {
        let http = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let location = format!("http://{}/rootDesc.xml", http.local_addr()?);
        let ssdp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let searched_at = ssdp.local_addr()?;
        thread::spawn(move || {
            let mut buffer = [0_u8; 2048];
            while let Ok((length, from)) = ssdp.recv_from(&mut buffer) {
                let search = String::from_utf8_lossy(buffer.get(..length).unwrap_or_default());
                let device = header(&search, "st").unwrap_or_default().to_owned();
                let answer = format!(
                    "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=120\r\nST: {device}\r\n\
                     Location: {location}\r\n\r\n"
                );
                let _ = ssdp.send_to(answer.as_bytes(), from);
            }
        });
        thread::spawn(move || {
            for stream in http.incoming().flatten() {
                let _ = answer(stream, &record);
            }
        });
        Ok(searched_at)
    }

    /// Answers one request on `stream`.
    fn answer(stream: std::net::TcpStream, record: &Mutex<Record>) -> std::io::Result<()> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut first = String::new();
        reader.read_line(&mut first)?;
        let mut head = String::new();
        let mut length = 0;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
                break;
            }
            if let Some(value) = header(&line, "content-length") {
                length = value.parse().unwrap_or(0);
            }
            head.push_str(&line);
        }
        let mut body = vec![0; length];
        std::io::Read::read_exact(&mut reader, &mut body)?;
        let body = String::from_utf8_lossy(&body);
        let (status, reply) = if first.starts_with("GET /rootDesc.xml") {
            (200, DESCRIPTION.to_owned())
        } else {
            let action = header(&head, "soapaction")
                .and_then(|named| named.trim_matches('"').split_once('#'))
                .map_or_default(|(_, action)| action.to_owned());
            let mut record = record.lock().unwrap_or_else(PoisonError::into_inner);
            reply_to(&action, &body, &mut record)
        };
        let mut stream = stream;
        // Sent in two chunks, as some routers send a long answer, to read those too.
        let (front, back) = reply.split_at(reply.len() / 2);
        write!(
            stream,
            "HTTP/1.1 {status} OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{front}\r\n{:x}\r\n\
             {back}\r\n0\r\n\r\n",
            front.len(),
            back.len()
        )
    }

    /// The status and body that answer a command.
    fn reply_to(action: &str, body: &str, record: &mut Record) -> (u16, String) {
        let argument = |name| element(body, name).unwrap_or_default().to_owned();
        let lease = argument("NewLeaseDuration");
        record.actions.push(if lease.is_empty() {
            action.to_owned()
        } else {
            format!("{action} {lease}")
        });
        match action {
            "GetExternalIPAddress" => (
                200,
                format!("<NewExternalIPAddress>{PUBLIC}</NewExternalIPAddress>"),
            ),
            "AddPortMapping" if record.only_permanent && lease != "0" => (
                500,
                "<s:Fault><detail><UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\">\
                 <errorCode>725</errorCode><errorDescription>OnlyPermanentLeasesSupported\
                 </errorDescription></UPnPError></detail></s:Fault>"
                    .to_owned(),
            ),
            "AddPortMapping" => {
                let port = argument("NewExternalPort").parse().unwrap_or(0);
                let to = format!(
                    "{}:{}",
                    argument("NewInternalClient"),
                    argument("NewInternalPort")
                );
                record.open.retain(|&(open, _)| open != port);
                record.open.push((port, to));
                (200, String::new())
            }
            "DeletePortMapping" => {
                let port = argument("NewExternalPort").parse().unwrap_or(0);
                record.open.retain(|&(open, _)| open != port);
                (200, String::new())
            }
            _ => (500, "<errorCode>401</errorCode>".to_owned()),
        }
    }

    /// The fake router at `searched_at`, found as `search` finds a real one.
    ///
    /// # Errors
    /// As `search`.
    pub fn find(searched_at: SocketAddr) -> Result<super::Gateway, super::Error> {
        search_at(searched_at, Ipv4Addr::LOCALHOST, Duration::from_secs(5))
    }
}

#[cfg(test)]
mod tests {
    use super::fake_router::{self, Record};
    use super::{
        Error, Gateway, ONLY_PERMANENT_LEASES, Url, element, elements, escape, header, read_answer,
        soap_body, unescape,
    };
    use std::net::{Ipv4Addr, SocketAddrV4};
    use std::sync::{Arc, Mutex, PoisonError};

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap_or_else(|| unreachable!("{text} is an address"))
    }

    #[test]
    fn an_answer_that_trickles_in_is_cut_off_at_its_deadline() -> std::io::Result<()> {
        use std::io::{Read as _, Write as _};
        use std::time::{Duration, Instant};
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = listener.local_addr()?;
        std::thread::spawn(move || {
            if let Ok((mut peer, _)) = listener.accept() {
                // A byte every so often, well within each read's own timeout, for ever.
                while peer.write_all(b"x").is_ok() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        });
        let started = Instant::now();
        let mut reader = super::Deadlined {
            stream: std::net::TcpStream::connect(address)?,
            deadline: started + Duration::from_millis(300),
        };
        let mut read = Vec::new();
        let outcome = reader.read_to_end(&mut read);
        assert_eq!(
            outcome.map_err(|error| error.kind()),
            Err(std::io::ErrorKind::TimedOut)
        );
        assert!(!read.is_empty(), "what came before the deadline was read");
        assert!(started.elapsed() < Duration::from_secs(2));
        Ok(())
    }

    #[test]
    fn a_search_answer_says_where_the_router_describes_itself() {
        let answer = "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=120\r\n\
                      LOCATION: http://192.168.1.1:5000/rootDesc.xml\r\nST: x\r\n\r\n";
        assert_eq!(
            header(answer, "location"),
            Some("http://192.168.1.1:5000/rootDesc.xml")
        );
        assert_eq!(header(answer, "usn"), None);
    }

    #[test]
    fn the_port_forwarding_service_is_found_in_a_device_inside_a_device() {
        let at = url("http://192.168.1.1:5000/rootDesc.xml");
        let gateway = Gateway::from_description(&at, fake_router::DESCRIPTION);
        assert_eq!(
            gateway,
            Some(Gateway {
                control: url("http://192.168.1.1:5000/ctl/IPConn"),
                service: "urn:schemas-upnp-org:service:WANIPConnection:1",
            })
        );
    }

    #[test]
    fn a_routers_base_address_and_relative_control_address_are_followed() {
        // An older router's form: a base address, a PPP connection, an address relative to
        // the base, and an escaped character in it.
        let description = "<root><URLBase>http://10.0.0.138:80/</URLBase><device><serviceList>\
            <service><serviceType>urn:schemas-upnp-org:service:WANPPPConnection:1</serviceType>\
            <controlURL>upnp/control?a=1&amp;b=2</controlURL></service></serviceList></device>\
            </root>";
        let gateway =
            Gateway::from_description(&url("http://10.0.0.138:1900/igd.xml"), description);
        assert_eq!(
            gateway.map(|gateway| (gateway.control, gateway.service)),
            Some((
                url("http://10.0.0.138:80/upnp/control?a=1&b=2"),
                "urn:schemas-upnp-org:service:WANPPPConnection:1"
            ))
        );
    }

    #[test]
    fn the_newer_service_is_preferred_and_a_router_without_one_is_none() {
        let both = "<service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1\
            </serviceType><controlURL>/one</controlURL></service><service><serviceType>\
            urn:schemas-upnp-org:service:WANIPConnection:2</serviceType><controlURL>/two\
            </controlURL></service>";
        let at = url("http://192.168.0.1/d.xml");
        let found = Gateway::from_description(&at, both).map(|gateway| gateway.control.path);
        assert_eq!(found.as_deref(), Some("/two"));
        let printer = "<service><serviceType>urn:schemas-upnp-org:service:Printer:1</serviceType>\
            <controlURL>/p</controlURL></service>";
        assert_eq!(Gateway::from_description(&at, printer), None);
    }

    #[test]
    fn addresses_are_read_from_where_they_are_given() {
        let at = url("http://192.168.1.1:5000/desc/root.xml?x=1");
        assert_eq!(
            at.join("/ctl/IP"),
            Some(url("http://192.168.1.1:5000/ctl/IP"))
        );
        assert_eq!(
            at.join("ctl"),
            Some(url("http://192.168.1.1:5000/desc/ctl"))
        );
        assert_eq!(
            at.join("http://10.0.0.1:80/c"),
            Some(url("http://10.0.0.1:80/c"))
        );
        assert_eq!(url("HTTP://10.0.0.1").path, "/");
        assert_eq!(Url::parse("https://10.0.0.1/"), None);
        assert_eq!(Url::parse("http:///x"), None);
        let port = |text: &str| url(text).address().map(|address| address.port()).ok();
        assert_eq!(port("http://127.0.0.1:5000/x"), Some(5000));
        assert_eq!(port("http://127.0.0.1/x"), Some(80));
        assert_eq!(port("http://[::1]/x"), Some(80));
        assert_eq!(port("http://[::1]:8080/x"), Some(8080));
    }

    #[test]
    fn elements_are_found_by_name_whatever_their_prefix() {
        let xml = "<?xml version=\"1.0\"?><s:Envelope><s:Body><u:Answer xmlns:u=\"x\">\
            <NewExternalIPAddress>1.2.3.4</NewExternalIPAddress><empty/><a>1</a><b:a>2</b:a>\
            </u:Answer></s:Body></s:Envelope>";
        assert_eq!(element(xml, "NewExternalIPAddress"), Some("1.2.3.4"));
        let body = element(xml, "Body").unwrap_or_default();
        assert!(
            body.starts_with("<u:Answer") && body.ends_with("</u:Answer>"),
            "{body}"
        );
        assert_eq!(elements(xml, "a").collect::<Vec<_>>(), ["1", "2"]);
        assert_eq!(element(xml, "empty"), None);
        assert_eq!(element(xml, "missing"), None);
        assert_eq!(element("<a>unclosed", "a"), None);
    }

    #[test]
    fn text_is_escaped_and_read_back() {
        let text = "Tom & Jerry's <\"game\">";
        assert_eq!(unescape(&escape(text)), text);
        assert_eq!(unescape("&amp;lt;"), "&lt;");
    }

    #[test]
    fn a_command_names_its_service_and_arguments_in_order() {
        let body = soap_body(
            "urn:x:1",
            "Do",
            &[("A", "1".to_owned()), ("B", "<&>".to_owned())],
        );
        assert!(body.contains("<u:Do xmlns:u=\"urn:x:1\"><A>1</A><B>&lt;&amp;&gt;</B></u:Do>"));
    }

    #[test]
    fn answers_are_read_by_length_in_chunks_or_to_their_end() {
        let chunked = "HTTP/1.1 500 Internal Server Error\r\ntransfer-encoding: chunked\r\n\r\n\
                       3;ext=1\r\nabc\r\nA\r\n0123456789\r\n0\r\n\r\n";
        assert_eq!(
            read_answer(chunked.as_bytes()).ok(),
            Some((500, "abc0123456789".to_owned()))
        );
        let to_end = "HTTP/1.0 200 OK\r\n\r\nall of it";
        assert_eq!(
            read_answer(to_end.as_bytes()).ok(),
            Some((200, "all of it".to_owned()))
        );
        assert!(matches!(
            read_answer("garbage".as_bytes()),
            Err(Error::Unreadable(_))
        ));
    }

    #[test]
    fn a_router_is_found_asked_its_address_and_opens_and_closes_a_port() -> Result<(), Error> {
        let record = Arc::new(Mutex::new(Record::default()));
        let gateway = fake_router::find(fake_router::start(Arc::clone(&record))?)?;
        assert_eq!(gateway.external_ip()?.to_string(), fake_router::PUBLIC);
        let local = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 20), 41313);
        gateway.add_port(41313, local, 7200, "B3313 & co")?;
        let open = |record: &Mutex<Record>| {
            record
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .open
                .clone()
        };
        assert_eq!(open(&record), [(41313, "192.168.1.20:41313".to_owned())]);
        gateway.remove_port(41313)?;
        assert_eq!(open(&record), []);

        record
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .only_permanent = true;
        match gateway.add_port(41313, local, 7200, "B3313") {
            Err(Error::Refused { code, description }) => {
                assert_eq!(code, ONLY_PERMANENT_LEASES);
                assert_eq!(description, "OnlyPermanentLeasesSupported");
            }
            other => unreachable!("the lease was not refused: {other:?}"),
        }
        Ok(())
    }

    #[test]
    fn refusals_are_told_in_the_users_words_where_known() {
        let refused = |code| Error::Refused {
            code,
            description: "ConflictInMappingEntry".to_owned(),
        };
        assert_eq!(
            refused(718).to_string(),
            "another device on your network already has that port (error 718)"
        );
        assert_eq!(
            refused(999).to_string(),
            "ConflictInMappingEntry (error 999)"
        );
    }
}
