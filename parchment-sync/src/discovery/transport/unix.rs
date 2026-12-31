use super::*;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::net::{self, AddressFamily, SocketFlags, SocketType, sockopt};
use std::os::unix::{io::AsFd, net::UnixStream};

pub(super) use reusable as receiver;

pub(super) fn reusable(group: SocketAddr) -> io::Result<UdpSocket> {
    let family = if group.is_ipv4() {
        AddressFamily::INET
    } else {
        AddressFamily::INET6
    };
    let fd = net::socket_with(family, SocketType::DGRAM, SocketFlags::CLOEXEC, None)?;
    sockopt::set_socket_reuseaddr(&fd, true)?;
    net::bind(&fd, &group)?;
    Ok(UdpSocket::from(fd))
}

pub(super) fn sender(socket: &UdpSocket, ip: IpAddr, index: u32) -> io::Result<()> {
    match ip {
        IpAddr::V4(ip) => {
            sockopt::set_ip_multicast_if(socket, &ip)?;
            socket.set_multicast_ttl_v4(1)?;
        }
        IpAddr::V6(_) => {
            sockopt::set_ipv6_multicast_if(socket, index)?;
            sockopt::set_ipv6_multicast_hops(socket, 1)?;
        }
    }
    Ok(())
}

pub(super) type Wake = UnixStream;
pub(super) fn wake_pair() -> io::Result<(Wake, UnixStream)> {
    UnixStream::pair()
}

pub(super) fn watch(fd: &impl AsFd) -> PollFd<'_> {
    PollFd::new(fd, PollFlags::IN)
}

pub(super) fn ready(event: &PollFd<'_>) -> bool {
    !event.revents().is_empty()
}

pub(super) fn wait(events: &mut [PollFd<'_>], timeout: Option<Duration>) -> io::Result<usize> {
    let timeout = timeout
        .map(Timespec::try_from)
        .transpose()
        .map_err(io::Error::other)?;
    Ok(poll(events, timeout.as_ref())?)
}
