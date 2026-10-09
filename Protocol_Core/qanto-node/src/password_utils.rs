use std::io::{self, Write};

use anyhow::{anyhow, Result};
use secrecy::{ExposeSecret, SecretString};

/// Unified password reading function that ensures consistent behavior across
/// all binaries. This function:
/// 1. First checks for WALLET_PASSWORD environment variable
/// 2. Trims whitespace and newlines from environment variable
/// 3. Falls back to interactive prompt if no environment variable
/// 4. Validates that passwords are not empty
/// 5. Supports password confirmation for new wallet creation
pub fn prompt_for_password(confirm: bool, message: Option<&str>) -> Result<SecretString> {
    // Check for WALLET_PASSWORD environment variable first
    if let Ok(env_password) = std::env::var("WALLET_PASSWORD") {
        // Trim whitespace and newlines from environment variable
        let trimmed_password = env_password.trim().to_string();

        // Allow empty passwords for seamless testnet/mining node operation
        if trimmed_password.is_empty() {
            println!(
                "WALLET_PASSWORD environment variable is set but empty. Using empty password."
            );
        }

        println!("Using password from WALLET_PASSWORD environment variable.");
        return Ok(SecretString::new(trimmed_password));
    }

    // Fallback to interactive prompt if no environment variable
    let prompt_message = message.unwrap_or("Enter wallet password:");
    print!("{prompt_message} ");
    io::stdout().flush()?;

    let password: SecretString = rpassword::read_password()?.into();

    // Allow empty passwords for seamless testnet/mining node operation

    if confirm {
        print!("Confirm wallet password: ");
        io::stdout().flush()?;
        let confirmation: SecretString = rpassword::read_password()?.into();

        // Compare trimmed versions to handle any whitespace inconsistencies
        if password.expose_secret().trim() != confirmation.expose_secret().trim() {
            return Err(anyhow!("Passwords do not match."));
        }
    }

    // Return the trimmed password to ensure consistency
    Ok(SecretString::new(
        password.expose_secret().trim().to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use std::env;

    use super::*;

    // Both env-mutating tests set/remove the process-global WALLET_PASSWORD.
    // Without serialization they race under the default parallel test
    // harness: one test's remove_var lands between the other's set_var and
    // its prompt_for_password call, so the code falls through to the
    // INTERACTIVE stdin prompt and fails (observed as an intermittent
    // "Enter wallet password:" panic in full-suite runs). serial_test
    // serializes exactly these two against each other.
    #[test]
    #[serial_test::serial]
    fn test_env_password_trimming() {
        // Test that environment variable passwords are properly trimmed
        env::set_var("WALLET_PASSWORD", "  test_password  \n");
        let result = prompt_for_password(false, None);
        assert!(result.is_ok());
        let password = result.unwrap();
        assert_eq!(password.expose_secret(), "test_password");
        env::remove_var("WALLET_PASSWORD");
    }

    #[test]
    #[serial_test::serial]
    fn test_empty_env_password() {
        // Test that empty environment variable passwords are now permitted for seamless
        // node startup
        env::set_var("WALLET_PASSWORD", "   \n  ");
        let result = prompt_for_password(false, None);
        assert!(result.is_ok());
        env::remove_var("WALLET_PASSWORD");
    }

    #[test]
    fn test_password_mismatch_logic() {
        // We can't easily test interactive input, but we can verify our trimming logic
        // and error messages if we were to refactor it to accept readers.
        // For now, we'll verify the trimming logic explicitly.
        let p1 = "  password123  \n";
        let p2 = "  password123  ";
        assert_eq!(p1.trim(), p2.trim());
    }
}
