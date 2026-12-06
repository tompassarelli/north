use super::*;

fn source(south: &std::path::Path) -> Source {
    std::fs::create_dir_all(south.join("secrets")).unwrap();
    std::fs::create_dir_all(south.join("agents")).unwrap();
    std::fs::write(south.join("agents/credentials.toml"), "[[credential]]\nsource = \"secrets/github-user.yaml\"\nreach = \"broker:github-user\"\n").unwrap();
    Source::Sops { secrets: south.join("secrets"), state: south.join("state") }
}

fn login(fields: &[(&str, &str)]) -> Login {
    let fields = fields.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
    Login::new(Source::Directory(std::path::PathBuf::from("/nonexistent")), fields, "http://127.0.0.1:1".to_owned()).unwrap()
}

fn get(login: &mut Login, path: &str, query: &[(&str, &str)], cookie: Option<&str>) -> String {
    let query = query.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
    let cookies = cookie.map(|cookie| (login.name.clone(), cookie.to_owned())).into_iter().collect();
    login.answer(&Target { path: path.to_owned(), query, cookies }).unwrap().0
}

#[test]
fn an_app_created_but_never_authorized_sends_the_owner_to_install_it_and_a_partial_one_does_not_panic() {
    let app = [("client_id", "Iv1.abc"), ("client_secret", "s"), ("app_slug", "north-repos-1")];
    let mut interrupted = login(&app);
    let start = format!("/{}", interrupted.start);
    assert!(get(&mut interrupted, &start, &[], None).contains("Location: https://github.com/apps/north%2Drepos%2D1/installations/new"));
    let mut finished = login(&[app[0], app[1], app[2], ("installed", "true")]);
    let start = format!("/{}", finished.start);
    assert!(get(&mut finished, &start, &[], None).contains("Location: https://github.com/login/oauth/authorize?client_id=Iv1%2Eabc"));
    let mut partial = login(&[("client_secret", "s")]);
    let start = format!("/{}", partial.start);
    assert!(get(&mut partial, &start, &[], None).contains("holds part of a GitHub App"));
}

#[test]
fn a_callback_without_the_start_cookie_or_state_is_refused_and_an_app_is_created_once() {
    let mut fresh = login(&[]);
    let start = format!("/{}", fresh.start);
    assert!(get(&mut fresh, &start, &[], None).contains(&format!("Set-Cookie: {}={}; HttpOnly", fresh.name, fresh.cookie)));
    assert!(get(&mut fresh, &start, &[], None).starts_with("HTTP/1.1 403"), "the start link handed out the session cookie twice");
    assert!(get(&mut fresh, "/", &[], None).starts_with("HTTP/1.1 403"));
    let (state, cookie) = (fresh.state.clone(), fresh.cookie.clone());
    assert!(get(&mut fresh, "/created", &[("code", "c"), ("state", &state)], None).starts_with("HTTP/1.1 403"));
    assert!(get(&mut fresh, "/created", &[("code", "c"), ("state", "other")], Some(&cookie)).starts_with("HTTP/1.1 404"));
    assert!(get(&mut fresh, "/authorized", &[("code", "c")], Some(&cookie)).starts_with("HTTP/1.1 404"));
    fresh.created = true;
    assert!(get(&mut fresh, "/created", &[("code", "c"), ("state", &state)], Some(&cookie)).starts_with("HTTP/1.1 404"));
    let mut existing = login(&[("client_id", "Iv1.abc"), ("client_secret", "s"), ("app_slug", "north-repos-1")]);
    let (state, cookie) = (existing.state.clone(), existing.cookie.clone());
    assert!(get(&mut existing, "/created", &[("code", "c"), ("state", &state)], Some(&cookie)).starts_with("HTTP/1.1 404"));
}

#[test]
fn the_owner_state_is_read_from_the_configured_directory_and_a_file_that_will_not_decrypt_is_an_error() {
    let south = tempfile::tempdir().unwrap();
    let source = source(south.path());
    assert_eq!(source.present(GITHUB_USER_FILE), Ok(None));
    std::fs::create_dir_all(south.path().join("state")).unwrap();
    std::fs::write(south.path().join("state").join(GITHUB_USER_FILE), "not sops\n").unwrap();
    std::fs::write(south.path().join("secrets").join(GITHUB_USER_FILE), "not sops\n").unwrap();
    assert!(source.present(GITHUB_USER_FILE).unwrap_err().contains(&format!("state/{GITHUB_USER_FILE}")), "an undecryptable state file fell through to secrets/");
    assert!(open(&source).is_err());
    std::fs::remove_file(south.path().join("state").join(GITHUB_USER_FILE)).unwrap();
    std::os::unix::fs::symlink(south.path().join("secrets").join(GITHUB_USER_FILE), south.path().join("state").join(GITHUB_USER_FILE)).unwrap();
    assert!(source.present(GITHUB_USER_FILE).unwrap_err().contains("symlink"), "a symlinked state file was read");
}

#[test]
fn a_sign_in_without_expiry_stays_fresh_and_one_with_expiry_refreshes_until_its_refresh_token_lapses() {
    let mut fields = BTreeMap::new();
    grant(&mut fields, &json!({ "access_token": "t1" }), 1000).unwrap();
    assert_eq!(due(&fields, 1_000_000_000), Ok(Some("t1".to_owned())));
    grant(&mut fields, &json!({ "access_token": "t2", "expires_in": 28800, "refresh_token": "r", "refresh_token_expires_in": 15_897_600 }), 1000).unwrap();
    assert_eq!(due(&fields, 1000), Ok(Some("t2".to_owned())));
    assert_eq!(due(&fields, 1000 + 28800 - 60), Ok(None));
    assert_eq!(due(&fields, 1000 + 15_897_600), Err(LAPSED.to_owned()));
    assert!(grant(&mut fields, &json!({ "error": "bad_refresh_token" }), 2000).unwrap_err().contains("bad_refresh_token"));
    assert_eq!(fields["token"], "t2");
}
