use std::{
    env, fs,
    fs::OpenOptions,
    io::Write,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    path::Path,
    time::Duration,
};

use sglp_discovery::{ActivationError, LaunchOrigin, Provider, Registry, Selection};
use tokio::{net::TcpListener, time::sleep};

fn endpoint() -> SocketAddrV4 {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let SocketAddr::V4(address) = listener.local_addr().unwrap() else {
        unreachable!()
    };
    address
}

fn register(
    registry: &Registry,
    program: &Path,
    id: &str,
    address: SocketAddrV4,
    allow_activation: bool,
) {
    registry
        .register(Provider {
            id: id.into(),
            versions: vec![1],
            endpoint: address,
            executable: program.into(),
        })
        .unwrap();
    registry
        .select(&Selection {
            provider_id: id.into(),
            allow_activation,
        })
        .unwrap();
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if LaunchOrigin::from_environment() == LaunchOrigin::GameActivation {
        let exe = env::current_exe().unwrap();
        let directory = exe.parent().unwrap();
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(directory.join("launches"))
            .unwrap()
            .write_all(b"launch\n")
            .unwrap();
        if directory.join("stall").exists() {
            sleep(Duration::from_millis(750)).await;
        } else {
            let endpoint: SocketAddrV4 = env::var("SGLP_ENDPOINT").unwrap().parse().unwrap();
            let listener = TcpListener::bind(endpoint).await.unwrap();
            sleep(Duration::from_millis(1500)).await;
            drop(listener);
        }
        return;
    }
    if env::args().nth(1).as_deref() == Some("--probe") {
        let path = env::args_os().nth(2).unwrap();
        Registry::new(std::path::PathBuf::from(path))
            .unwrap()
            .ready(Duration::from_secs(5))
            .await
            .unwrap();
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let registry = Registry::new(root.path().join("registry")).unwrap();
    let current = env::current_exe().unwrap();
    let program = root.path().join(current.file_name().unwrap());
    fs::copy(current, &program).unwrap();
    let credential = root.path().join("credential");
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(&credential)
        .unwrap()
        .write_all("a".repeat(64).as_bytes())
        .unwrap();
    assert_eq!(
        sglp_discovery::read_token_file(&credential)
            .unwrap()
            .expose_secret()
            .len(),
        64
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&credential, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            sglp_discovery::read_token_file(&credential)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }
    let budget = Duration::from_secs(5);

    assert!(matches!(
        registry.ready(budget).await,
        Err(ActivationError::NoProvider)
    ));
    let address = endpoint();
    let invalid = Provider {
        id: "../bad".into(),
        versions: vec![1],
        endpoint: address,
        executable: program.clone(),
    };
    assert!(registry.register(invalid).is_err());
    let invalid = Provider {
        id: "bad".into(),
        versions: vec![1],
        endpoint: SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 99),
        executable: program.clone(),
    };
    assert!(registry.register(invalid).is_err());
    register(&registry, &program, "test.provider", address, false);
    assert!(matches!(
        registry.ready(budget).await,
        Err(ActivationError::PermissionDenied)
    ));
    assert!(!root.path().join("launches").exists());

    registry
        .select(&Selection {
            provider_id: "test.provider".into(),
            allow_activation: true,
        })
        .unwrap();
    let (one, two, three) = tokio::join!(
        registry.ready(budget),
        registry.ready(budget),
        registry.ready(budget)
    );
    assert_eq!(one.unwrap().endpoint, address);
    assert_eq!(two.unwrap().endpoint, address);
    assert_eq!(three.unwrap().endpoint, address);
    assert_eq!(
        fs::read_to_string(root.path().join("launches")).unwrap(),
        "launch\n"
    );
    sleep(Duration::from_millis(1700)).await;

    let record = Provider {
        id: "test.provider".into(),
        versions: vec![1],
        endpoint: endpoint(),
        executable: program.clone(),
    };
    registry.register(record).unwrap();
    assert!(matches!(
        registry.ready(budget).await,
        Err(ActivationError::PermissionDenied)
    ));
    registry
        .select(&Selection {
            provider_id: "test.provider".into(),
            allow_activation: true,
        })
        .unwrap();
    let start_probe = || {
        tokio::process::Command::new(&program)
            .arg("--probe")
            .arg(root.path().join("registry"))
            .spawn()
            .unwrap()
    };
    let (mut probe_a, mut probe_b) = (start_probe(), start_probe());
    let (status_a, status_b) = tokio::join!(probe_a.wait(), probe_b.wait());
    assert!(status_a.unwrap().success() && status_b.unwrap().success());
    assert_eq!(
        fs::read_to_string(root.path().join("launches")).unwrap(),
        "launch\nlaunch\n"
    );
    sleep(Duration::from_millis(1700)).await;

    fs::write(root.path().join("stall"), []).unwrap();
    register(&registry, &program, "test.slow", endpoint(), true);
    assert!(matches!(
        registry.ready(Duration::from_millis(300)).await,
        Err(ActivationError::TimedOut)
    ));
    sleep(Duration::from_millis(850)).await;
    fs::remove_file(program).unwrap();
    assert!(matches!(
        registry.ready(budget).await,
        Err(ActivationError::NotInstalled)
    ));
}
