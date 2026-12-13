//! Plain-language explanations for the most common network, TLS and file
//! errors, with a hint of what to check.

use crate::i18n::tr;
use crate::{t, tk};

/// An explained error: what happened, what to check and the original technical text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explained {
    pub title: String,
    /// What to check. Empty when there is no useful hint.
    pub hint: String,
    /// The original message, for anyone who wants the detail.
    pub detail: String,
}

struct Rule {
    any: &'static [&'static str],
    title: &'static str,
    hint: &'static str,
}

/// Checked in order: the most specific first.
const RULES: &[Rule] = &[
    Rule {
        any: &["certificaterequired", "certificate required"],
        title: tk!("The server asks for a client certificate"),
        hint: tk!("Add one for this domain in Settings, under Client certificates."),
    },
    Rule {
        any: &["client certificate for", "client certificate does not work", "certificado de cliente para", "el certificado de cliente no sirve"],
        title: tk!("The client certificate could not be used"),
        hint: tk!("Check it in Settings, under Client certificates."),
    },
    Rule {
        any: &["certnotvalidforname", "notvalidforname", "not valid for name", "hostname mismatch"],
        title: tk!("The server certificate belongs to another domain"),
        hint: tk!("Check that the address is right. If it is a test server, you can turn off \"Verify TLS certificates\" in Settings."),
    },
    Rule {
        any: &["certificate has expired", "certexpired", "invalid peer certificate: expired"],
        title: tk!("The server certificate has expired"),
        hint: tk!("Let whoever runs the server know. If it is a test server, you can turn off \"Verify TLS certificates\" in Settings."),
    },
    Rule {
        any: &["unknownissuer", "unknown issuer", "self signed", "self-signed", "selfsigned", "invalid peer certificate", "certificate verify failed"],
        title: tk!("The server certificate is not trusted"),
        hint: tk!("If it is a test server with its own certificate, you can turn off \"Verify TLS certificates\" in Settings."),
    },
    Rule {
        any: &["invalidcontenttype", "corrupt message", "wrong version number", "http2 error: connection error detected: frame with invalid size", "invalid http version parsed"],
        title: tk!("The server does not speak HTTPS at that address"),
        hint: tk!("Try http:// instead of https://, or check the port."),
    },
    Rule {
        any: &["proxy authentication required", "status code 407", "407 proxy"],
        title: tk!("The proxy asks for a username and password"),
        hint: tk!("Write them in the proxy address in Settings: http://user:password@proxy:port."),
    },
    Rule {
        any: &["{{"],
        title: tk!("Some variables have no value"),
        hint: tk!("Pick an environment that has them, or define them in the collection."),
    },
    Rule {
        any: &["dns error", "failed to lookup address", "name or service not known", "no such host", "nodename nor servname", "temporary failure in name resolution", "no address associated"],
        title: tk!("The domain was not found"),
        hint: tk!("Check that the address is spelled right and that you are online. If it uses a variable, make sure the selected environment has it."),
    },
    Rule {
        any: &["connection refused", "os error 111", "os error 10061", "actively refused"],
        title: tk!("The server refused the connection"),
        hint: tk!("Check that the server is running and that the port is right."),
    },
    Rule {
        any: &["timed out", "se agotó el tiempo", "timeout", "deadline has elapsed", "os error 110", "os error 10060"],
        title: tk!("The server took too long to respond"),
        hint: tk!("You can raise the timeout in Settings, or try again later."),
    },
    Rule {
        any: &["connection reset", "os error 104", "os error 10054", "broken pipe", "connection closed before message completed", "unexpected eof", "peer closed connection"],
        title: tk!("The server closed the connection"),
        hint: tk!("It may be restarting or rejecting the request. Try again and check the address and the port."),
    },
    Rule {
        any: &["network is unreachable", "no route to host", "host is unreachable", "os error 101", "os error 113"],
        title: tk!("There is no way to reach that server"),
        hint: tk!("Check your internet connection or the VPN."),
    },
    Rule {
        any: &["too many redirects", "demasiadas redirecciones"],
        title: tk!("Too many redirects"),
        hint: tk!("The server redirects in a loop. You can turn off \"Follow redirects\" in Settings to see the first response."),
    },
    Rule {
        any: &["proxy"],
        title: tk!("The proxy could not be used"),
        hint: tk!("Check the proxy address in Settings, or leave it empty to use the system one."),
    },
    Rule {
        any: &["relative url without a base", "empty host", "invalid url", "url inválida", "invalid domain character", "invalid port number", "builder error for url"],
        title: tk!("The address is not valid"),
        hint: tk!("Write it in full, starting with http:// or https://."),
    },
    Rule {
        any: &["no such file or directory", "os error 2)", "cannot find the file", "cannot find the path"],
        title: tk!("The file was not found"),
        hint: tk!("Check the path. The file may have been moved or deleted."),
    },
    Rule {
        any: &["permission denied", "os error 13", "access is denied"],
        title: tk!("There is no permission to read the file"),
        hint: tk!("Check the file permissions or pick another one."),
    },
];

/// Explains an error. `fallback` is the title when it is not recognized.
pub fn explain(raw: &str, fallback: &str) -> Explained {
    let low = raw.to_lowercase();
    for r in RULES {
        if r.any.iter().any(|n| low.contains(n)) {
            return Explained { title: tr(r.title).into(), hint: tr(r.hint).into(), detail: raw.trim().to_string() };
        }
    }
    Explained { title: fallback.into(), hint: String::new(), detail: raw.trim().to_string() }
}

/// Plain-language message for a file error, with the path.
pub fn io_message(path: &str, e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    let what = match e.kind() {
        NotFound => t!("does not exist").to_string(),
        PermissionDenied => t!("no permission to read it").to_string(),
        IsADirectory => t!("it is a folder, not a file").to_string(),
        _ => e.to_string(),
    };
    format!("{}: {what}", path.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_common_errors() {
        let cases = [
            ("Could not connect: client error (Connect): tcp connect error: Connection refused (os error 111)", "The server refused the connection"),
            ("Could not connect: dns error: failed to lookup address information: Name or service not known", "The domain was not found"),
            ("Timed out: operation timed out", "The server took too long to respond"),
            ("Se agotó el tiempo de espera", "The server took too long to respond"),
            ("invalid peer certificate: UnknownIssuer", "The server certificate is not trusted"),
            ("invalid peer certificate: NotValidForName", "The server certificate belongs to another domain"),
            ("invalid peer certificate: Expired", "The server certificate has expired"),
            ("received fatal alert: CertificateRequired", "The server asks for a client certificate"),
            ("received corrupt message of type InvalidContentType", "The server does not speak HTTPS at that address"),
            ("Too many redirects", "Too many redirects"),
            ("Could not read the certificate /x.crt: No such file or directory (os error 2)", "The file was not found"),
            ("builder error: relative URL without a base", "The address is not valid"),
        ];
        for (raw, title) in cases {
            let e = explain(raw, "Other");
            assert_eq!(e.title, title, "{raw}");
            assert!(!e.hint.is_empty());
            assert_eq!(e.detail, raw);
        }
        let e = explain("something odd", "The request could not be completed");
        assert_eq!(e.title, "The request could not be completed");
        assert!(e.hint.is_empty());
    }

    #[test]
    fn file_errors() {
        let e = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(io_message(" /a.txt ", &e), "/a.txt: does not exist");
    }
}
