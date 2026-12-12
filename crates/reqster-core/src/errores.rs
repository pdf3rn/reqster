//! Explicaciones en palabras simples para los errores de red, TLS y
//! archivos más comunes, con una pista de qué revisar.

/// Un error explicado: qué pasó, qué revisar y el texto técnico original.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explained {
    pub title: String,
    /// Qué revisar. Vacío si no hay una pista útil.
    pub hint: String,
    /// El mensaje original, para quien quiera el detalle.
    pub detail: String,
}

struct Rule {
    any: &'static [&'static str],
    title: &'static str,
    hint: &'static str,
}

/// Se revisan en orden: las más específicas primero.
const RULES: &[Rule] = &[
    Rule {
        any: &["certificaterequired", "certificate required"],
        title: "El servidor pide un certificado de cliente",
        hint: "Agregalo en Ajustes, en Certificados de cliente, para este dominio.",
    },
    Rule {
        any: &["certificado de cliente para", "el certificado de cliente no sirve"],
        title: "No se pudo usar el certificado de cliente",
        hint: "Revisalo en Ajustes, en Certificados de cliente.",
    },
    Rule {
        any: &["certnotvalidforname", "notvalidforname", "not valid for name", "hostname mismatch"],
        title: "El certificado del servidor es de otro dominio",
        hint: "Revisá que la dirección sea la correcta. Si es un servidor de prueba, podés desactivar «Verificar certificados TLS» en Ajustes.",
    },
    Rule {
        any: &["certificate has expired", "certexpired", "invalid peer certificate: expired"],
        title: "El certificado del servidor está vencido",
        hint: "Avisale a quien administra el servidor. Si es de prueba, podés desactivar «Verificar certificados TLS» en Ajustes.",
    },
    Rule {
        any: &["unknownissuer", "unknown issuer", "self signed", "self-signed", "selfsigned", "invalid peer certificate", "certificate verify failed"],
        title: "El certificado del servidor no es de confianza",
        hint: "Si es un servidor de prueba con certificado propio, podés desactivar «Verificar certificados TLS» en Ajustes.",
    },
    Rule {
        any: &["invalidcontenttype", "corrupt message", "wrong version number", "http2 error: connection error detected: frame with invalid size", "invalid http version parsed"],
        title: "El servidor no habla HTTPS en esa dirección",
        hint: "Probá con http:// en lugar de https://, o revisá el puerto.",
    },
    Rule {
        any: &["proxy authentication required", "status code 407", "407 proxy"],
        title: "El proxy pide usuario y contraseña",
        hint: "Escribilos en la dirección del proxy en Ajustes: http://usuario:clave@proxy:puerto.",
    },
    Rule {
        any: &["{{"],
        title: "Hay variables sin valor",
        hint: "Elegí un entorno que las tenga o definilas en la colección.",
    },
    Rule {
        any: &["dns error", "failed to lookup address", "name or service not known", "no such host", "nodename nor servname", "temporary failure in name resolution", "no address associated"],
        title: "No se encontró el dominio",
        hint: "Revisá que la dirección esté bien escrita y que tengas internet. Si usa una variable, fijate que el entorno elegido la tenga.",
    },
    Rule {
        any: &["connection refused", "os error 111", "os error 10061", "actively refused"],
        title: "El servidor rechazó la conexión",
        hint: "Revisá que el servidor esté encendido y que el puerto sea el correcto.",
    },
    Rule {
        any: &["se agotó el tiempo", "timed out", "timeout", "deadline has elapsed", "os error 110", "os error 10060"],
        title: "El servidor tardó demasiado en responder",
        hint: "Podés subir el tiempo máximo de espera en Ajustes, o probar más tarde.",
    },
    Rule {
        any: &["connection reset", "os error 104", "os error 10054", "broken pipe", "connection closed before message completed", "unexpected eof", "peer closed connection"],
        title: "El servidor cortó la conexión",
        hint: "Puede estar reiniciándose o rechazar la petición. Probá de nuevo y revisá la dirección y el puerto.",
    },
    Rule {
        any: &["network is unreachable", "no route to host", "host is unreachable", "os error 101", "os error 113"],
        title: "No hay forma de llegar a ese servidor",
        hint: "Revisá tu conexión a internet o la VPN.",
    },
    Rule {
        any: &["demasiadas redirecciones", "too many redirects"],
        title: "Demasiadas redirecciones",
        hint: "El servidor redirige en círculo. Podés desactivar «Seguir redirecciones» en Ajustes para ver la primera respuesta.",
    },
    Rule {
        any: &["proxy"],
        title: "No se pudo usar el proxy",
        hint: "Revisá la dirección del proxy en Ajustes, o dejala vacía para usar la del sistema.",
    },
    Rule {
        any: &["relative url without a base", "empty host", "invalid url", "url inválida", "invalid domain character", "invalid port number", "builder error for url"],
        title: "La dirección no es válida",
        hint: "Escribila completa, con http:// o https:// adelante.",
    },
    Rule {
        any: &["no such file or directory", "os error 2)", "cannot find the file", "cannot find the path"],
        title: "No se encontró el archivo",
        hint: "Revisá la ruta. Puede que el archivo se haya movido o borrado.",
    },
    Rule {
        any: &["permission denied", "os error 13", "access is denied"],
        title: "No hay permiso para leer el archivo",
        hint: "Revisá los permisos del archivo o elegí otro.",
    },
];

/// Explica un error. `fallback` es el título si no se reconoce.
pub fn explain(raw: &str, fallback: &str) -> Explained {
    let low = raw.to_lowercase();
    for r in RULES {
        if r.any.iter().any(|n| low.contains(n)) {
            return Explained { title: r.title.into(), hint: r.hint.into(), detail: raw.trim().to_string() };
        }
    }
    Explained { title: fallback.into(), hint: String::new(), detail: raw.trim().to_string() }
}

/// Mensaje de un error de archivo en palabras simples, con la ruta.
pub fn io_message(path: &str, e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    let what = match e.kind() {
        NotFound => "no existe".to_string(),
        PermissionDenied => "no hay permiso para leerlo".to_string(),
        IsADirectory => "es una carpeta, no un archivo".to_string(),
        _ => e.to_string(),
    };
    format!("{}: {what}", path.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconoce_errores_comunes() {
        let cases = [
            ("No se pudo conectar: client error (Connect): tcp connect error: Connection refused (os error 111)", "El servidor rechazó la conexión"),
            ("No se pudo conectar: dns error: failed to lookup address information: Name or service not known", "No se encontró el dominio"),
            ("Se agotó el tiempo de espera: operation timed out", "El servidor tardó demasiado en responder"),
            ("invalid peer certificate: UnknownIssuer", "El certificado del servidor no es de confianza"),
            ("invalid peer certificate: NotValidForName", "El certificado del servidor es de otro dominio"),
            ("invalid peer certificate: Expired", "El certificado del servidor está vencido"),
            ("received fatal alert: CertificateRequired", "El servidor pide un certificado de cliente"),
            ("received corrupt message of type InvalidContentType", "El servidor no habla HTTPS en esa dirección"),
            ("Demasiadas redirecciones", "Demasiadas redirecciones"),
            ("No se pudo leer el certificado /x.crt: No such file or directory (os error 2)", "No se encontró el archivo"),
            ("builder error: relative URL without a base", "La dirección no es válida"),
        ];
        for (raw, title) in cases {
            let e = explain(raw, "Otro");
            assert_eq!(e.title, title, "{raw}");
            assert!(!e.hint.is_empty());
            assert_eq!(e.detail, raw);
        }
        let e = explain("algo raro", "No se pudo completar la petición");
        assert_eq!(e.title, "No se pudo completar la petición");
        assert!(e.hint.is_empty());
    }

    #[test]
    fn errores_de_archivo() {
        let e = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(io_message(" /a.txt ", &e), "/a.txt: no existe");
    }
}
