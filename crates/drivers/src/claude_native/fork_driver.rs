//! The `Driver` of a stream-json fork (CodeBuddy, Qoder): [`ClaudeNativeDriver`] behind a
//! "this CLI is not installed" refusal. One definition, so a method added to `Driver` is
//! forwarded for every fork or for none.

/// Implements `Driver` for `$driver`, a struct with an `inner: ClaudeNativeDriver` and a
/// `missing: Option<String>` (what to say when the CLI is absent). `$kind` is its
/// `DriverKind`; the optional items are further `Driver` methods the fork overrides.
///
/// Every default-implemented method is forwarded too, or takeover, refresh and the lookup
/// report would silently stop working for the fork.
macro_rules! impl_fork_driver {
    ($driver:ty, $kind:expr $(, { $($extra:item)* })?) => {
        impl $driver {
            /// Refuses a session no CLI can run, saying what to install, instead of failing
            /// to spawn it. Asked per session: the CLI may have been installed (or removed)
            /// since the hub started.
            fn check(
                &self,
                spec: &::crossagents_core::SessionSpec,
            ) -> ::std::result::Result<(), ::crossagents_core::CoreError> {
                $crate::claude_native::dialect::check_cli_available(
                    &self.inner,
                    self.missing.as_deref(),
                    spec,
                )
            }
        }

        #[::async_trait::async_trait]
        impl ::crossagents_core::Driver for $driver {
            fn name(&self) -> &str {
                ::crossagents_core::Driver::name(&self.inner)
            }

            fn kind(&self) -> ::crossagents_core::DriverKind {
                $kind
            }

            fn capabilities(&self) -> ::crossagents_core::Capabilities {
                ::crossagents_core::Driver::capabilities(&self.inner)
            }

            fn models(&self) -> ::std::vec::Vec<::std::string::String> {
                ::crossagents_core::Driver::models(&self.inner)
            }

            fn installed(&self) -> bool {
                ::crossagents_core::Driver::installed(&self.inner)
            }

            async fn cli_status(&self) -> ::std::option::Option<::crossagents_core::CliStatus> {
                Some(self.inner.status().await)
            }

            /// Asked at hub startup, in the background: a local `--version`, nothing the
            /// account providers do per account.
            async fn probe_cli(&self) {
                ::crossagents_core::Driver::probe_cli(&self.inner).await;
            }

            fn refresh_cli(&self) {
                ::crossagents_core::Driver::refresh_cli(&self.inner);
            }

            fn cli_places(&self) -> ::std::vec::Vec<::std::string::String> {
                ::crossagents_core::Driver::cli_places(&self.inner)
            }

            async fn open(
                &self,
                spec: ::crossagents_core::SessionSpec,
            ) -> ::std::result::Result<
                ::std::boxed::Box<dyn ::crossagents_core::DriverSession>,
                ::crossagents_core::CoreError,
            > {
                self.check(&spec)?;
                ::crossagents_core::Driver::open(&self.inner, spec).await
            }

            async fn resume(
                &self,
                session_id: &str,
                spec: ::crossagents_core::SessionSpec,
            ) -> ::std::result::Result<
                ::std::boxed::Box<dyn ::crossagents_core::DriverSession>,
                ::crossagents_core::CoreError,
            > {
                self.check(&spec)?;
                ::crossagents_core::Driver::resume(&self.inner, session_id, spec).await
            }

            async fn adopt(
                &self,
                session_id: &str,
                turn_running: bool,
                spec: ::crossagents_core::SessionSpec,
            ) -> ::std::result::Result<
                ::std::option::Option<::std::boxed::Box<dyn ::crossagents_core::DriverSession>>,
                ::crossagents_core::CoreError,
            > {
                ::crossagents_core::Driver::adopt(&self.inner, session_id, turn_running, spec).await
            }

            $($($extra)*)?
        }
    };
}

pub(crate) use impl_fork_driver;
