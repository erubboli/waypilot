//! One non-persistent, user-selected window. No monitor or region fallback.
use ashpd::desktop::{
    PersistMode, ResponseError,
    screencast::{CursorMode, Screencast, SourceType},
};
use futures_util::{
    StreamExt,
    future::{Either, select},
};
use std::{future::Future, os::fd::OwnedFd, pin::pin};

#[derive(Debug, thiserror::Error)]
pub enum PortalError {
    #[error(transparent)]
    Stream(#[from] crate::pipewire::StreamError),
    #[error("Window sharing cancelled.")]
    Cancelled,
    #[error("The desktop does not support isolated window selection with a hidden cursor.")]
    Unsupported,
    #[error("The portal did not confirm exactly one window. Sharing refused.")]
    UnexpectedSource,
    #[error("Window sharing failed. Check the desktop portal and PipeWire.")]
    Unavailable,
    #[error("Could not confirm session closure. Check the desktop sharing indicator.")]
    CloseFailed,
}

impl From<ashpd::Error> for PortalError {
    fn from(error: ashpd::Error) -> Self {
        match error {
            ashpd::Error::Response(ResponseError::Cancelled) => Self::Cancelled,
            _ => Self::Unavailable,
        }
    }
}

fn validate(streams: &[(Option<SourceType>, u32)]) -> Result<u32, PortalError> {
    match streams {
        [(Some(SourceType::Window), id)] => Ok(*id),
        _ => Err(PortalError::UnexpectedSource),
    }
}

/// Runs the consumer only after consent. Stop also interrupts the picker. The
/// consumer future is dropped before Close, releasing its PipeWire descriptor.
pub async fn with_window<F: Future<Output = Result<(), crate::pipewire::StreamError>>>(
    stop: impl Future<Output = ()>,
    consume: impl FnOnce(OwnedFd, u32) -> F,
) -> Result<(), PortalError> {
    let portal = Screencast::new().await?;
    if !portal
        .available_source_types()
        .await?
        .contains(SourceType::Window)
        || !portal
            .available_cursor_modes()
            .await?
            .contains(CursorMode::Hidden)
    {
        return Err(PortalError::Unsupported);
    }
    let session = portal.create_session().await?;
    enum End {
        PortalClosed,
        CloseRequested,
    }
    let result = {
        let sharing = async {
            let mut closed = session.receive_closed().await?;
            let open = async {
                portal
                    .select_sources(
                        &session,
                        CursorMode::Hidden,
                        SourceType::Window.into(),
                        false,
                        None,
                        PersistMode::DoNot,
                    )
                    .await?
                    .response()?;
                let response = portal.start(&session, None).await?.response()?;
                let sources: Vec<_> = response
                    .streams()
                    .iter()
                    .map(|s| (s.source_type(), s.pipe_wire_node_id()))
                    .collect();
                let node = validate(&sources)?;
                let fd = portal.open_pipe_wire_remote(&session).await?;
                consume(fd, node).await?;
                Ok::<_, PortalError>(())
            };
            match select(closed.next(), pin!(open)).await {
                Either::Left((Some(()), _)) => Ok(End::PortalClosed),
                Either::Left((None, _)) => Err(PortalError::Unavailable),
                Either::Right((result, _)) => result.map(|_| End::CloseRequested),
            }
        };
        match select(pin!(stop), pin!(sharing)).await {
            Either::Left(_) => Ok(End::CloseRequested),
            Either::Right((result, _)) => result,
        }
    };
    if !matches!(result, Ok(End::PortalClosed)) {
        let close = session.close().await;
        // A failed media stream does not mean the portal grant was revoked.
        if close.is_err() && matches!(result, Ok(_) | Err(PortalError::Stream(_))) {
            return Err(PortalError::CloseFailed);
        }
    }
    result.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_one_confirmed_window() {
        use SourceType::*;
        assert_eq!(validate(&[(Some(Window), 8)]).unwrap(), 8);
        for invalid in [
            vec![],
            vec![(Some(Monitor), 1)],
            vec![(Some(Virtual), 1)],
            vec![(None, 1)],
            vec![(Some(Window), 1), (Some(Window), 2)],
        ] {
            assert!(matches!(
                validate(&invalid),
                Err(PortalError::UnexpectedSource)
            ));
        }
    }

    #[test]
    fn cancelled_picker_has_a_distinct_result() {
        assert!(matches!(
            PortalError::from(ashpd::Error::Response(ResponseError::Cancelled)),
            PortalError::Cancelled
        ));
    }
}
