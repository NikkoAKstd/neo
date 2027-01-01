//! Isolation réseau d'un appel (Linux) : un espace de noms réseau VIDE pour la commande.
//!
//! Entre `fork` et `exec`, l'enfant fait `unshare(CLONE_NEWUSER | CLONE_NEWNET)`. Sans root ni
//! capacité (le démon n'en a aucune), seul un espace de noms utilisateur permet de créer un
//! espace de noms réseau : c'est le mécanisme réaliste ici. Conséquences, dites sans détour :
//! - l'espace de noms réseau n'a que `lo` (éteint) : aucune interface, aucune route, pas de socket
//!   abstrait partagé avec l'hôte ; la commande n'atteint RIEN, ni Internet, ni le loopback du
//!   serveur, ni le réseau local, ni les métadonnées cloud, quelle que soit la famille d'adresses ;
//! - `exec` fait perdre ses capacités à l'enfant (son uid n'a pas de correspondance dans le nouvel
//!   espace de noms utilisateur) : il ne peut ni remonter `lo` ni changer de réseau ;
//! - en contrepartie, l'unité doit autoriser la création d'espaces de noms `user` et `net`
//!   (`RestrictNamespaces=user net`, drop-in `isolation.conf` que pose `install.sh`), ce qui laisse aux
//!   commandes la surface noyau des espaces de noms utilisateur non privilégiés ; si le noyau ou
//!   l'unité le refusent, l'appel est REFUSÉ (échec fermé), jamais lancé sans isolement.
//!
//! En mode `allowlist`, l'enfant crée en plus, dans son espace de noms, le socket d'écoute du proxy
//! (`127.0.0.53:3128` après avoir allumé `lo`) et le passe au démon par `SCM_RIGHTS` : le démon
//! accepte les connexions des commandes et les sert depuis SON espace de noms ([`super::netproxy`]).
//!
//! Tout ce qui s'exécute entre `fork` et `exec` n'utilise que des appels système (pas
//! d'allocation).

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

/// Ce que l'enfant doit faire de son réseau.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildNet {
    /// Rien : le réseau du démon (mode `open`).
    None,
    /// Espace de noms vide, sans rien dedans.
    Isolated,
    /// Espace de noms vide avec le socket d'écoute du proxy, envoyé sur `sock`.
    Proxied { sock: RawFd },
    /// Comme `Proxied`, et l'uid du démon a une correspondance ([`INNER_ID`], sans privilège) dans
    /// l'espace de noms utilisateur : sans elle Chromium ne peut pas créer les espaces de noms de
    /// son propre bac à sable.
    Mapped { sock: RawFd, uid: u32, gid: u32 },
}

/// L'uid et le gid que voit le programme d'un appel `Mapped` : jamais 0, il garderait sinon des
/// capacités dans son espace de noms après `exec`.
const INNER_ID: &[u8] = b"1000 ";

/// Entre `fork` et `exec`. Aucune allocation. (Public pour les tests d'isolation seulement.)
#[doc(hidden)]
pub fn child_net(net: ChildNet) -> io::Result<()> {
    if net == ChildNet::None {
        return Ok(());
    }
    // SAFETY: appel système sans pointeur.
    if unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let sock = match net {
        ChildNet::Proxied { sock } => sock,
        ChildNet::Mapped { sock, uid, gid } => {
            write_file(c"/proc/self/setgroups", b"deny")?;
            write_map(c"/proc/self/uid_map", uid)?;
            write_map(c"/proc/self/gid_map", gid)?;
            sock
        }
        ChildNet::None | ChildNet::Isolated => return Ok(()),
    };
    lo_up()?;
    // SAFETY: structures locales, descripteurs ouverts par ce code.
    unsafe {
        let l = libc::socket(
            libc::AF_INET,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        );
        if l < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut addr: libc::sockaddr_in = std::mem::zeroed();
        addr.sin_family = libc::AF_INET as libc::sa_family_t;
        addr.sin_port = super::netproxy::PROXY_ADDR.port().to_be();
        addr.sin_addr = libc::in_addr {
            s_addr: u32::from_ne_bytes([127, 0, 0, 53]),
        };
        if libc::bind(
            l,
            &addr as *const libc::sockaddr_in as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        ) != 0
            || libc::listen(l, 32) != 0
        {
            let e = io::Error::last_os_error();
            libc::close(l);
            return Err(e);
        }
        let r = send_fd(sock, l);
        libc::close(l);
        r?;
    }
    Ok(())
}

/// `lo` allumée dans un espace de noms réseau neuf : sans elle, aucune connexion vers 127.0.0.0/8.
/// Sans allocation.
pub(crate) fn lo_up() -> io::Result<()> {
    // SAFETY: structures locales, descripteur fermé ici.
    unsafe {
        let s = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if s < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut ifr: libc::ifreq = std::mem::zeroed();
        ifr.ifr_name[0] = b'l' as libc::c_char;
        ifr.ifr_name[1] = b'o' as libc::c_char;
        if libc::ioctl(s, libc::SIOCGIFFLAGS as _, &mut ifr) != 0 {
            let e = io::Error::last_os_error();
            libc::close(s);
            return Err(e);
        }
        ifr.ifr_ifru.ifru_flags |= (libc::IFF_UP | libc::IFF_RUNNING) as libc::c_short;
        if libc::ioctl(s, libc::SIOCSIFFLAGS as _, &mut ifr) != 0 {
            let e = io::Error::last_os_error();
            libc::close(s);
            return Err(e);
        }
        libc::close(s);
    }
    Ok(())
}

/// `1000 <id> 1` dans une table de correspondance. Sans allocation.
fn write_map(path: &std::ffi::CStr, id: u32) -> io::Result<()> {
    let mut line = [0u8; 32];
    let mut n = INNER_ID.len();
    line[..n].copy_from_slice(INNER_ID);
    let mut digits = [0u8; 10];
    let (mut left, mut d) = (id, digits.len());
    loop {
        d -= 1;
        digits[d] = b'0' + (left % 10) as u8;
        left /= 10;
        if left == 0 {
            break;
        }
    }
    let len = digits.len() - d;
    line[n..n + len].copy_from_slice(&digits[d..]);
    n += len;
    line[n..n + 2].copy_from_slice(b" 1");
    write_file(path, &line[..n + 2])
}

/// Un seul `write` dans un fichier de `/proc`. Sans allocation.
pub(crate) fn write_file(path: &std::ffi::CStr, data: &[u8]) -> io::Result<()> {
    // SAFETY: chemin terminé par un zéro, tampon local, descripteur fermé ici.
    unsafe {
        let fd = libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let n = libc::write(fd, data.as_ptr() as *const libc::c_void, data.len());
        let e = io::Error::last_os_error();
        libc::close(fd);
        if n != data.len() as isize {
            return Err(e);
        }
    }
    Ok(())
}

/// `SCM_RIGHTS` : envoie `fd` sur `sock` (un octet de charge utile). Sans allocation.
unsafe fn send_fd(sock: RawFd, fd: RawFd) -> io::Result<()> {
    let mut byte = 0u8;
    let mut iov = libc::iovec {
        iov_base: &mut byte as *mut u8 as *mut libc::c_void,
        iov_len: 1,
    };
    // Tampon aligné pour un `cmsghdr` + un descripteur.
    let mut buf = [0u64; 8];
    let mut msg: libc::msghdr = std::mem::zeroed();
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = buf.as_mut_ptr() as *mut libc::c_void;
    msg.msg_controllen = libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) as _;
    let c = libc::CMSG_FIRSTHDR(&msg);
    (*c).cmsg_level = libc::SOL_SOCKET;
    (*c).cmsg_type = libc::SCM_RIGHTS;
    (*c).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
    std::ptr::copy_nonoverlapping(
        &fd as *const RawFd as *const u8,
        libc::CMSG_DATA(c),
        std::mem::size_of::<RawFd>(),
    );
    if libc::sendmsg(sock, &msg, 0) < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Côté démon : le socket d'écoute envoyé par l'enfant. À appeler après `spawn` (l'enfant a envoyé
/// avant `exec`, que `spawn` attend).
#[doc(hidden)]
pub fn recv_listener(ours: &std::os::unix::net::UnixStream) -> io::Result<std::net::TcpListener> {
    let mut byte = 0u8;
    let mut iov = libc::iovec {
        iov_base: &mut byte as *mut u8 as *mut libc::c_void,
        iov_len: 1,
    };
    let mut buf = [0u64; 8];
    // SAFETY: tampons locaux, lecture d'un message de contrôle borné.
    let fd = unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = buf.as_mut_ptr() as *mut libc::c_void;
        msg.msg_controllen = std::mem::size_of_val(&buf) as _;
        let n = libc::recvmsg(
            ours.as_raw_fd(),
            &mut msg,
            libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC,
        );
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        let c = libc::CMSG_FIRSTHDR(&msg);
        if c.is_null() || (*c).cmsg_level != libc::SOL_SOCKET || (*c).cmsg_type != libc::SCM_RIGHTS
        {
            return Err(io::Error::other("the isolated child sent no listener"));
        }
        let mut fd: RawFd = -1;
        std::ptr::copy_nonoverlapping(
            libc::CMSG_DATA(c),
            &mut fd as *mut RawFd as *mut u8,
            std::mem::size_of::<RawFd>(),
        );
        fd
    };
    if fd < 0 {
        return Err(io::Error::other("the isolated child sent no listener"));
    }
    // SAFETY: descripteur reçu, que nous possédons seuls.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    Ok(std::net::TcpListener::from(owned))
}

/// Le réseau d'un appel, préparé avant `spawn` et mené jusqu'au bout après.
pub(in crate::daemon) struct Isolation {
    plan: super::net::NetPlan,
    /// Bouts du canal par lequel l'enfant envoie le socket d'écoute (`allowlist` seulement).
    pair: Option<(
        std::os::unix::net::UnixStream,
        std::os::unix::net::UnixStream,
    )>,
}

impl Isolation {
    pub(in crate::daemon) fn new(plan: &super::net::NetPlan) -> Result<Isolation, String> {
        let pair = match plan {
            super::net::NetPlan::Allow(..) => Some(
                std::os::unix::net::UnixStream::pair()
                    .map_err(|e| format!("cannot create the network channel: {e}"))?,
            ),
            _ => None,
        };
        Ok(Isolation {
            plan: plan.clone(),
            pair,
        })
    }

    /// Ce que l'enfant fait entre `fork` et `exec` (entiers seulement : le descripteur reste
    /// ouvert jusqu'à [`Isolation::started`]).
    pub(in crate::daemon) fn child(&self) -> ChildNet {
        match (&self.plan, &self.pair) {
            (super::net::NetPlan::Open, _) => ChildNet::None,
            (_, Some((_, theirs))) => ChildNet::Proxied {
                sock: theirs.as_raw_fd(),
            },
            _ => ChildNet::Isolated,
        }
    }

    /// Variables d'environnement à ajouter à la commande.
    pub(in crate::daemon) fn env(&self) -> Vec<(&'static str, &'static str)> {
        match self.plan {
            super::net::NetPlan::Allow(..) => super::net::proxy_env(),
            _ => Vec::new(),
        }
    }

    /// Le message d'un `spawn` qui échoue quand l'isolement était demandé : jamais une commande
    /// lancée sans lui.
    pub(in crate::daemon) fn spawn_error(&self, program: &str, e: &io::Error) -> String {
        if self.plan == super::net::NetPlan::Open {
            return format!("cannot start {program}: {e}");
        }
        format!(
            "cannot start {program} with the {} ({e}); the tool \
             daemon may not create user and network namespaces (RestrictNamespaces= in its unit, \
             kernel.unprivileged_userns_clone, user.max_user_namespaces or \
             kernel.apparmor_restrict_unprivileged_userns): the command was not run",
            crate::client::ISOLATION_REFUSED
        )
    }

    /// Après `spawn` : reçoit le socket d'écoute et lance le proxy. `None` hors `allowlist`.
    pub(in crate::daemon) fn started(self) -> Result<Option<super::netproxy::ProxyHandle>, String> {
        let super::net::NetPlan::Allow(rules, internal) = self.plan else {
            return Ok(None);
        };
        let Some((ours, theirs)) = self.pair else {
            return Err("the network proxy has no channel".to_string());
        };
        drop(theirs);
        let std_listener = recv_listener(&ours)
            .map_err(|e| format!("cannot set up the network proxy of the call: {e}"))?;
        std_listener
            .set_nonblocking(true)
            .map_err(|e| format!("cannot set up the network proxy of the call: {e}"))?;
        let listener = tokio::net::TcpListener::from_std(std_listener)
            .map_err(|e| format!("cannot set up the network proxy of the call: {e}"))?;
        let proxy = std::sync::Arc::new(super::netproxy::Proxy::new(rules).internal(internal));
        Ok(Some(super::netproxy::serve(listener, proxy)))
    }
}
