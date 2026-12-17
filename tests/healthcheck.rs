use std::{
    io::{Read, Write},
    net::TcpListener,
    process::Command,
    thread,
};

#[test]
fn cli_checks_local_health_and_propagates_failure() {
    for (status, code) in [("200 OK", 0), ("503 Unavailable", 1)] {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut connection, _) = socket.accept().unwrap();
            let mut bytes = [0; 1024];
            let n = connection.read(&mut bytes).unwrap();
            assert!(bytes[..n].starts_with(b"GET /healthz HTTP/1.1"));
            write!(
                connection,
                "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        });
        let result = Command::new(env!("CARGO_BIN_EXE_idlarr"))
            .arg("healthcheck")
            .env("PORT", port.to_string())
            .status()
            .unwrap();
        server.join().unwrap();
        assert_eq!(result.code(), Some(code));
    }
}
