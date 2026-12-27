//! Registration through the D-Bus interface of Avahi.

use crate::{Error, Service};
use std::time::Duration;
use zbus::wire::OwnedObjectPath;
use zbus::{Connection, Proxy, block_on};

const BUS_NAME: &str = "org.freedesktop.Avahi";
const TIMEOUT: Duration = Duration::from_secs(5);

/// "Any" for network interfaces and protocols.
const ANY: i32 = -1;

const ESTABLISHED: i32 = 2;
const COLLISION: i32 = 3;
const FAILURE: i32 = 4;

/// Services that Avahi announces while the connection exists.
pub struct Group(Proxy<'static>);

impl Group {
    pub fn announce(services: &[Service], attempt: u32) -> Result<Self, Error> {
        block_on(async {
            let connection = zbus::connection::Builder::system()
                .method_timeout(TIMEOUT)
                .build()
                .await?;
            let group = Self(create(connection).await?);
            for service in services {
                let name = service.name_for(attempt);
                let body = (
                    ANY,
                    ANY,
                    0_u32,
                    name.as_str(),
                    service.kind,
                    "",
                    "",
                    service.port,
                    service.txt_items(),
                );
                let () = group.0.call("AddService", &body).await.map_err(collision)?;
            }
            let () = group.0.call("Commit", &()).await?;
            Ok(group)
        })
    }

    /// Whether the services are still announced.
    pub fn check(&self) -> Result<(), Error> {
        let state: i32 = block_on(self.0.call("GetState", &()))?;
        match state {
            COLLISION => Err(Error::Collision),
            FAILURE => Err(Error::Failed),
            ..=ESTABLISHED => Ok(()),
            _ => Err(Error::Failed),
        }
    }
}

/// Whether Avahi can be reached.
pub fn is_running() -> bool {
    let state: Result<i32, zbus::Error> = block_on(async {
        let connection = zbus::connection::Builder::system()
            .method_timeout(TIMEOUT)
            .build()
            .await?;
        let server = "org.freedesktop.Avahi.Server";
        let server = Proxy::new_owned(connection, BUS_NAME, "/", server).await?;
        server.call("GetState", &()).await
    });
    state.is_ok()
}

async fn create(connection: Connection) -> Result<Proxy<'static>, Error> {
    let server = "org.freedesktop.Avahi.Server";
    let server = Proxy::new_owned(connection.clone(), BUS_NAME, "/", server).await?;
    let path: OwnedObjectPath = server.call("EntryGroupNew", &()).await?;
    let interface = "org.freedesktop.Avahi.EntryGroup";
    let path = path.into_inner();
    Ok(Proxy::new_owned(connection, BUS_NAME, path, interface).await?)
}

fn collision(error: zbus::Error) -> Error {
    match &error {
        zbus::Error::MethodError(name, ..) if name.as_str().ends_with("CollisionError") => {
            Error::Collision
        }
        _ => Error::Bus(error),
    }
}
