//! Sonde : la même requête de liste répétée, pour isoler un blocage du client HTTP.
use std::time::Instant;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).unwrap_or("/api/v1/pods?limit=500".into());
    let client = kube::Client::try_default().await?;
    for i in 0..6 {
        let t = Instant::now();
        let req = http::Request::get(&path).body(Vec::new())?;
        let fut = client.request_text(req);
        match tokio::time::timeout(std::time::Duration::from_secs(15), fut).await {
            Ok(Ok(body)) => println!("essai {i} : {} octets en {:?}", body.len(), t.elapsed()),
            Ok(Err(e)) => println!("essai {i} : erreur {e} après {:?}", t.elapsed()),
            Err(_) => println!("essai {i} : BLOQUÉ > 15 s"),
        }
    }
    Ok(())
}
