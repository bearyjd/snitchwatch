// Referenced only by cfg(test); never registered as a QML injection API.
#[cxx::bridge]
pub mod ffi {
    unsafe extern "C++" {
        include!("ip_research_test.h");
        type ConnectionsModel = crate::connections_model::qobject::ConnectionsModel;
        type IpResearchModel = super::super::qobject::IpResearchModel;
        #[namespace = "snitchwatch"]
        type ResearchSource = super::super::qobject::ResearchSource;
        #[namespace = "snitchwatch::test"]
        #[rust_name = "new_connections"]
        fn newResearchConnections() -> UniquePtr<ConnectionsModel>;
        #[namespace = "snitchwatch::test"]
        #[rust_name = "new_model"]
        fn newResearchModel(source: Pin<&mut ConnectionsModel>) -> UniquePtr<IpResearchModel>;
        #[namespace = "snitchwatch::test"]
        #[rust_name = "wrong_source"]
        fn wrongResearchSource() -> UniquePtr<IpResearchModel>;
        #[namespace = "snitchwatch::test"]
        #[rust_name = "off_thread_refused"]
        fn researchOffThreadRefused(source: &ResearchSource) -> bool;
        #[namespace = "snitchwatch::test"]
        #[rust_name = "projection_changes"]
        fn researchProjectionChanges(source: Pin<&mut ConnectionsModel>);
    }

    // The QObject types originate in other bridges, which do not use
    // UniquePtr. Request their ownership shims only in this test bridge.
    impl UniquePtr<ConnectionsModel> {}
    impl UniquePtr<IpResearchModel> {}
}
