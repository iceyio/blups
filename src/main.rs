use blups::config::Config;
use blups::docker::Docker;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let docker = Docker::new(Config::from_env()?.docker);
    println!("blups: docker {}", docker.version().await?);
    Ok(())
}
