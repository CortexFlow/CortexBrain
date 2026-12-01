use crate::command_runner::{CommandRunner, RealCommandRunner};
use crate::errors::CliError;
use crate::essential::{BASE_COMMAND, connect_to_client, create_config_file, create_configs};
use clap::{Args, Subcommand};
use colored::Colorize;
use k8s_openapi::api::core::v1::ConfigMap;
use kube::core::response::StatusSummary::Failure;
use kube::core::Status;
use kube::{Api, Client, Error};
use std::thread::sleep;
use std::{process::Command, thread, time::Duration};

// docs:
//
// Custom enum definition:
// InstallationType:
//      - used to pass installation files. Can be used for:
//          - Install components by passing a Vec<String> containing the components urls
//          - Install a simple-example by passing the component url (String)
//
//

enum InstallationType {
    Components(Vec<String>),
    SimpleExample(String),
}

// docs:
//
// main cortexflow installation function to install all the cortexflow components:
// This function creates the cortexflow namespace, manages the metadata file creation and removes the temporary installation files

#[derive(Subcommand, Debug, Clone)]
pub enum InstallCommands {
    #[command(
        name = "cortexflow",
        about = "Install all the CortexBrain core components"
    )]
    All,
    #[command(
        name = "simple-example",
        about = "Deploys a simple example contained in deploy-test-pod.yaml"
    )]
    TestPods,
    #[command(name = "blocklist", about = "Install or Repair blocklist configmap")]
    Blocklist,
}

//install args
#[derive(Args, Debug)]
pub struct InstallArgs {
    #[command(subcommand)]
    pub install_cmd: InstallCommands,
}

// docs:
//
// main cortexflow installation function to install all the cortexflow components:
// This function creates the cortexflow namespace, manages the metadata file creation and removes the temporary installation files

pub async fn install_cortexflow() -> Result<(), CliError> {
    println!(
        "{} {}",
        "=====>".blue().bold(),
        "Preparing cortexflow installation".white()
    );
    println!(
        "{} {}",
        "=====>".blue().bold(),
        "Creating the config files".white()
    );
    println!(
        "{} {}",
        "=====>".blue().bold(),
        "Creating cortexflow namespace".white()
    );
    Command::new("kubectl")
        .args(["create", "namespace", "cortexflow"])
        .output()
        .expect("Failed to create cortexflow namespace");

    let metadata_configs = create_configs();
    create_config_file(metadata_configs).await?;
    install_cluster_components().await?;
    Ok(())
}

// docs:
//
// main cortexflow installation function to install the examples:
// This function installs the demostration examples

pub async fn install_simple_example() -> Result<(), CliError> {
    println!(
        "{} {}",
        "=====>".blue().bold(),
        "Installing simple example".white()
    );
    install_simple_example_component().await?;
    Ok(())
}

//docs:
//
// This function manages the installation of the cortexflow cluster components
// Steps:
//      - Connects to kubernetes client
//      - Copies installation files from the offcial github repository
//      - Executes the install_components function
//      - Executes the rm_installation_files to remove the temporary installation files
//
// Returns an CliError if something fails

async fn install_cluster_components() -> Result<(), CliError> {
    match connect_to_client().await {
        Ok(_) => {
            println!(
                "{} {}",
                "=====>".blue().bold(),
                "Copying installation files".white()
            );
            download_installation_files(
                InstallationType::Components(
                    vec![
                        "https://raw.githubusercontent.com/CortexFlow/CortexBrain/refs/heads/main/core/src/testing/configmap-role.yaml".to_string(),
                        "https://raw.githubusercontent.com/CortexFlow/CortexBrain/refs/heads/main/core/src/testing/rolebinding.yaml".to_string(),
                        "https://raw.githubusercontent.com/CortexFlow/CortexBrain/refs/heads/main/core/src/testing/cortexflow-rolebinding.yaml".to_string(),
                        "https://raw.githubusercontent.com/CortexFlow/CortexBrain/refs/heads/main/core/src/testing/identity.yaml".to_string(),
                        "https://raw.githubusercontent.com/CortexFlow/CortexBrain/refs/heads/main/core/src/testing/agent.yaml".to_string(),
                        "https://raw.githubusercontent.com/CortexFlow/CortexBrain/refs/heads/main/core/src/testing/metrics.yaml".to_string()
                    ]
                )
            )?;
            thread::sleep(Duration::from_secs(1));
            install_components("cortexbrain")?;
            println!("\n");
            rm_installation_files(InstallationType::Components(vec![
                "configmap-role.yaml".to_string(),
                "rolebinding.yaml".to_string(),
                "cortexflow-rolebinding.yaml".to_string(),
                "identity.yaml".to_string(),
                "metrics.yaml".to_string(),
                "agent.yaml".to_string(),
            ]))?;
            println!(
                "{} {}",
                "=====>".blue().bold(),
                "installation completed".white()
            );
            Ok(())
        }
        Err(e) => {
            return {
                Err(CliError::ClientError(Error::Api(Box::new(Status {
                    status: Some(Failure),
                    message: "Failed to connect to kubernetes client".to_string(),
                    reason: e.to_string(),
                    code: 404,
                    metadata: None,
                    details: None,
                }))))
            };
        }
    }
}

//docs:
//
// This function manages the installation of the examples
// Steps:
//      - Connects to kubernetes client
//      - Copies examples files from the offcial github repository
//      - Executes the install_example function
//      - Executes the rm_example_installation_file to remove the temporary installation files
//
// Returns an CliError if something fails

async fn install_simple_example_component() -> Result<(), CliError> {
    match connect_to_client().await {
        Ok(_) => {
            println!(
                "{} {}",
                "=====>".blue().bold(),
                "Copying installation files".white()
            );
            download_installation_files(
                InstallationType::SimpleExample(
                    "https://raw.githubusercontent.com/CortexFlow/CortexBrain/refs/heads/feature/ebpf-core/core/src/testing/deploy-test-pod.yaml".to_string()
                )
            )?;
            thread::sleep(Duration::from_secs(1));
            install_components("simple-example")?;
            println!("\n");
            rm_installation_files(InstallationType::SimpleExample(
                "deploy-test-pod.yaml".to_string(),
            ))?;
            println!(
                "{} {}",
                "=====>".blue().bold(),
                "installation completed".white()
            );
            Ok(())
        }
        Err(e) => {
            return {
                Err(CliError::ClientError(Error::Api(Box::new(Status {
                    status: Some(Failure),
                    message: "Failed to connect to kubernetes client".to_string(),
                    reason: e.to_string(),
                    code: 404,
                    metadata: None,
                    details: None,
                }))))
            };
        }
    }
}

// docs:
pub async fn install_blocklist_configmap() -> Result<(), CliError> {
    match connect_to_client().await {
        Ok(client) => install_blocklist_configmap_with_client(client).await,
        Err(e) => Err(CliError::ClientError(Error::Api(Box::new(Status {
            status: Some(Failure),
            message: "Failed to connect to kubernetes client".to_string(),
            reason: e.to_string(),
            code: 404,
            metadata: None,
            details: None,
        })))),
    }
}

// docs:
//
// Split out of install_blocklist_configmap so the blocklist-checking logic can be
// exercised in tests against a fake kube Client, without requiring a real cluster.

async fn install_blocklist_configmap_with_client(client: Client) -> Result<(), CliError> {
    println!(
        "{} {}",
        "=====>".blue().bold(),
        "Checking if the Blocklist configmap exists"
    );
    sleep(Duration::from_secs(1));
    let blocklist_exists = check_if_blocklist_exists(client).await?;
    if !blocklist_exists {
        println!(
            "{} {}",
            "=====>".blue().bold(),
            "Blocklist configmap does not exist".red().bold()
        );
        sleep(Duration::from_secs(1));
        println!("{} {}", "=====>".bold().blue(), "Creating configmap");
        let metdata_configs = create_configs();
        sleep(Duration::from_secs(1));
        match create_config_file(metdata_configs).await {
            Ok(_) => {
                println!(
                    "{} {}",
                    "=====>".bold().blue(),
                    "Configmap created/repaired successfully".bold().green()
                )
            }
            Err(e) => {
                return Err(CliError::InstallerError {
                    reason: e.to_string(),
                });
            }
        }
        return Ok(());
    } else {
        println!()
    }

    Ok(())
}

// docs:
async fn check_if_blocklist_exists(client: Client) -> Result<bool, CliError> {
    let namespace = "cortexflow";
    let name = "cortexbrain-client-config";
    let api: Api<ConfigMap> = Api::namespaced(client, namespace);
    match api.get(name).await {
        Ok(_) => {
            println!(
                "{} {}",
                "=====>".bold().blue(),
                "Blocklist configmap exists".green().bold()
            );
            Ok(true)
        }
        Err(_) => {
            println!(
                "{} {}",
                "=====>".bold().blue(),
                "Blocklist configmap doesn not exists".red().bold(),
            );
            Ok(false)
        }
    }
}

//docs:
//
// This is an auxiliary function to help manage the cortexflow components during the installation
// Steps:
//      - Read the Vec<&str> with the list of components to install
//      - Executes the apply_component function
//

fn install_components(components_type: &str) -> Result<(), CliError> {
    install_components_with(&RealCommandRunner, components_type)
}

fn install_components_with(
    runner: &dyn CommandRunner,
    components_type: &str,
) -> Result<(), CliError> {
    if components_type == "cortexbrain" {
        let files_to_install = vec![
            "configmap-role.yaml",
            "rolebinding.yaml",
            "cortexflow-rolebinding.yaml",
            "identity.yaml",
            "metrics.yaml",
            "agent.yaml",
        ];
        let tot_files = files_to_install.len();

        println!(
            "{} {}",
            "=====>".blue().bold(),
            "Installing cortexflow components".white()
        );
        let mut i = 1;

        for component in files_to_install {
            println!(
                "{} {}{}{}{}{} {} {}",
                "=====>".blue().bold(),
                "(",
                i,
                "/",
                tot_files,
                ")",
                "Applying",
                component.to_string().green().bold()
            );
            apply_component_with(runner, component)?;
            i = i + 1;
        }
    } else if components_type == "simple-example" {
        let files_to_install = vec!["deploy-test-pod.yaml"];
        let tot_files = files_to_install.len();
        let mut i = 1;

        for component in files_to_install {
            println!(
                "{} {}{}{}{}{} {} {}",
                "=====>".blue().bold(),
                "(",
                i,
                "/",
                tot_files,
                ")",
                "Applying",
                component.to_string().green().bold()
            );
            apply_component_with(runner, component)?;
            i = i + 1;
        }
    } else {
        return Err(CliError::InstallerError {
            reason: "No installation type selected".to_string(),
        });
    }
    Ok(())
}

//docs:
//
// This is an auxiliary function to help manage the cortexflow components during the installation
// Steps:
//      - Read the file name of a kubernetes manifest (e.g agent.yaml)
//      - Applies the manifest using the command kubectl apply -f <filename>
//
// Returns an CliError if something fails

fn apply_component_with(runner: &dyn CommandRunner, file: &str) -> Result<(), CliError> {
    let args = ["apply".to_string(), "-f".to_string(), file.to_string()];
    let output = runner
        .run(BASE_COMMAND, &args)
        .map_err(|e| CliError::InstallerError {
            reason: e.to_string(),
        })?;

    if !output.status.success() {
        return Err(CliError::InstallerError {
            reason: format!(
                "Error installing file: {}:\n{}",
                file,
                String::from_utf8_lossy(&output.stderr)
            ),
        });
    } else {
        println!("✅ Applied {}", file);
    }
    thread::sleep(Duration::from_secs(2));
    Ok(())
}

//docs:
//
// This is an auxiliary function to download all the installation files
// Steps:
//      - Read the Vec<String> containing the file names of the installation files from the InstallationType enum
//      - Download the corresponding installation files from the github repository
//
// Returns an CliError if something fails

fn download_installation_files(installation_files: InstallationType) -> Result<(), CliError> {
    match installation_files {
        InstallationType::Components(files) => {
            for src in files.iter() {
                download_file(&src)?;
            }
        }
        InstallationType::SimpleExample(file) => {
            download_file(&file)?;
        }
    }
    println!("\n");
    Ok(())
}

//docs:
//
// This is an auxiliary function to specifically remove the installation files after the installation
// Steps:
//      - Read the Vec<String> containing the file names of the installation files from the InstallationType enum
//      - Executes the rm_file function for each installation file
//
// Returns an CliError if something fails

fn rm_installation_files(file_to_remove: InstallationType) -> Result<(), CliError> {
    println!(
        "{} {}",
        "=====>".blue().bold(),
        "Removing temporary installation files".white()
    );
    match file_to_remove {
        InstallationType::Components(files) => {
            for src in files.iter() {
                rm_file(&src)?;
            }
        }
        InstallationType::SimpleExample(file) => {
            rm_file(&file)?;
        }
    }

    Ok(())
}

//docs:
//
// This is an auxiliary function to help manage the cortexflow components during the installation
// Steps:
//      - Read the url name of a kubernetes manifest
//      - Download the manifest file from the cortexflow repository
//
// Returns a CliError if something fails

fn download_file(src: &str) -> Result<(), CliError> {
    download_file_with(&RealCommandRunner, src)
}

fn download_file_with(runner: &dyn CommandRunner, src: &str) -> Result<(), CliError> {
    let args = [src.to_string()];
    let output = runner
        .run("wget", &args)
        .map_err(|e| CliError::InstallerError {
            reason: e.to_string(),
        })?;

    if !output.status.success() {
        return Err(CliError::InstallerError {
            reason: format!(
                "Error copying file: {}.\n{}",
                src,
                String::from_utf8_lossy(&output.stderr)
            ),
        });
    } else {
        println!("✅ Copied file from {} ", src);
    }
    thread::sleep(Duration::from_secs(2));
    Ok(())
}

//docs:
//
// This is an auxiliary function to help manage the cortexflow components during the installation
// Steps:
//      - Read the file name
//      - Removes the file using the rm -f <filename>
//
// Returns an CliError if something fails

fn rm_file(file_to_remove: &str) -> Result<(), CliError> {
    // rm -f never fails for a missing file, so check existence first
    if !std::path::Path::new(file_to_remove).exists() {
        return Err(CliError::InstallerError {
            reason: format!("File not found: {}", file_to_remove),
        });
    }

    let output = Command::new("rm")
        .args(["-f", file_to_remove])
        .output()
        .map_err(|e| CliError::InstallerError {
            reason: e.to_string(),
        })?;

    if !output.status.success() {
        return Err(CliError::InstallerError {
            reason: format!(
                "Error removing file: {}:\n{}",
                file_to_remove,
                String::from_utf8_lossy(&output.stderr)
            ),
        });
    } else {
        println!("✅ Removed file {}", file_to_remove);
    }

    thread::sleep(Duration::from_secs(2));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn test_download_file_with_success() {
        let runner = crate::command_runner::test_support::StubCommandRunner::success("");
        assert!(download_file_with(&runner, "https://example.com/file.yaml").is_ok());
    }

    #[test]
    fn test_download_file_with_command_failure() {
        let runner = crate::command_runner::test_support::StubCommandRunner::failure("404 Not Found");
        assert!(download_file_with(&runner, "https://example.com/missing.yaml").is_err());
    }

    #[test]
    fn test_download_file_with_io_error() {
        let runner = crate::command_runner::test_support::StubCommandRunner::io_error();
        assert!(download_file_with(&runner, "https://example.com/file.yaml").is_err());
    }

    #[test]
    fn test_rm_file_failure_cleanup() {
        let file_name = "test_rm_file_failure_cleanup.txt";
        // Attempt to clean up a non-existent file
        assert!(rm_file(file_name).is_err());
    }

    #[test]
    fn test_rm_file_success_cleanup() {
        let file_name = "test_rm_file_success_cleanup.txt";
        std::fs::write(file_name, "test content").unwrap();
        // Clean up a file that exists
        assert!(rm_file(file_name).is_ok());
    }

    // docs: builds a fake kube Client backed by an in-memory tower service, so the
    // Kubernetes API calls never leave the process or touch a real cluster.
    fn mock_client(status: http::StatusCode, body: String) -> Client {
        let service = tower::service_fn(move |_req: http::Request<kube::client::Body>| {
            let body = body.clone();
            async move {
                let response = http::Response::builder()
                    .status(status)
                    .body(http_body_util::Full::new(bytes::Bytes::from(body)))
                    .unwrap();
                Ok::<_, std::convert::Infallible>(response)
            }
        });
        Client::new(service, "cortexflow")
    }

    fn configmap_found_body() -> String {
        serde_json::json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {
                "name": "cortexbrain-client-config",
                "namespace": "cortexflow"
            },
            "data": {}
        })
        .to_string()
    }

    fn configmap_not_found_body() -> String {
        serde_json::json!({
            "apiVersion": "v1",
            "kind": "Status",
            "status": "Failure",
            "message": "configmaps \"cortexbrain-client-config\" not found",
            "reason": "NotFound",
            "code": 404
        })
        .to_string()
    }

    #[tokio::test]
    async fn test_check_if_blocklist_exists_true() {
        let client = mock_client(http::StatusCode::OK, configmap_found_body());
        let exists = check_if_blocklist_exists(client).await.unwrap();
        assert!(exists);
    }

    #[tokio::test]
    async fn test_check_if_blocklist_exists_false() {
        let client = mock_client(http::StatusCode::NOT_FOUND, configmap_not_found_body());
        let exists = check_if_blocklist_exists(client).await.unwrap();
        assert!(!exists);
    }

    #[tokio::test]
    async fn test_install_blocklist_configmap_with_client_already_exists() {
        // When the configmap already exists no creation attempt is made, so this
        // is safe to exercise end-to-end against the fake client.
        let client = mock_client(http::StatusCode::OK, configmap_found_body());
        assert!(install_blocklist_configmap_with_client(client).await.is_ok());
    }

    #[test]
    fn test_install_components_with_invalid_type() {
        let runner = crate::command_runner::test_support::StubCommandRunner::success("");
        assert!(install_components_with(&runner, "not-a-real-type").is_err());
    }

    #[test]
    fn test_install_components_with_simple_example_success() {
        let runner = crate::command_runner::test_support::StubCommandRunner::success("");
        assert!(install_components_with(&runner, "simple-example").is_ok());
    }

    #[test]
    fn test_install_components_with_cortexbrain_success() {
        let runner = crate::command_runner::test_support::StubCommandRunner::success("");
        assert!(install_components_with(&runner, "cortexbrain").is_ok());
    }

    #[test]
    fn test_install_components_with_apply_failure() {
        let runner = crate::command_runner::test_support::StubCommandRunner::failure("kubectl error");
        assert!(install_components_with(&runner, "simple-example").is_err());
    }

    #[derive(clap::Parser)]
    struct InstallCommandsHarness {
        #[command(subcommand)]
        cmd: InstallCommands,
    }

    #[test]
    fn test_install_commands_parses_cortexflow() {
        let parsed = InstallCommandsHarness::try_parse_from(["cfcli", "cortexflow"]).unwrap();
        assert!(matches!(parsed.cmd, InstallCommands::All));
    }

    #[test]
    fn test_install_commands_parses_simple_example() {
        let parsed = InstallCommandsHarness::try_parse_from(["cfcli", "simple-example"]).unwrap();
        assert!(matches!(parsed.cmd, InstallCommands::TestPods));
    }

    #[test]
    fn test_install_commands_parses_blocklist() {
        let parsed = InstallCommandsHarness::try_parse_from(["cfcli", "blocklist"]).unwrap();
        assert!(matches!(parsed.cmd, InstallCommands::Blocklist));
    }

    #[test]
    fn test_install_commands_rejects_unknown_subcommand() {
        assert!(InstallCommandsHarness::try_parse_from(["cfcli", "not-a-command"]).is_err());
    }
}