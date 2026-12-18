use crate::config::{DetectionConfig, RedactionConfig};

use super::redact::Redactor;
use super::redact::engine::{
    Redaction, RedactionFinding, Rule, SecretKind, Tier, always, redact_json_with, redact_with,
    secret_values_with, soft_values_with,
};
use super::redact::{heuristics, tier1};

/// Tier-2 secret detector used by the export, git-sync and cloud gates and by `scrub --ids`.
/// It runs the tier-1 formats and `[redaction] extra_patterns` first (findings marked `hard`,
/// never allowed through a gate), then the generic heuristics and `[detection] extra_patterns`.
/// Detection never changes stored text on its own.
#[derive(Clone)]
pub struct Detector {
    hard_extra: Vec<Rule>,
    soft_extra: Vec<Rule>,
}

impl Default for Detector {
    fn default() -> Self {
        Self::new(&Redactor::default(), &DetectionConfig::default())
    }
}

impl Detector {
    pub fn new(redactor: &Redactor, detection: &DetectionConfig) -> Self {
        let soft_extra = detection
            .extra_patterns
            .iter()
            .filter_map(|p| Rule::compile(SecretKind::Custom, p, always, Tier::Soft))
            .collect();
        Self {
            hard_extra: redactor.user_rules().to_vec(),
            soft_extra,
        }
    }

    pub fn from_config(redaction: &RedactionConfig, detection: &DetectionConfig) -> Self {
        Self::new(&Redactor::from_config(redaction), detection)
    }

    fn rules(&self) -> impl Iterator<Item = &Rule> {
        tier1::RULES
            .iter()
            .chain(self.hard_extra.iter())
            .chain(heuristics::RULES.iter())
            .chain(self.soft_extra.iter())
    }

    /// Every finding replaced by its marker. Used by `scrub --ids` and to mask error text.
    pub fn redact(&self, input: &str) -> Redaction {
        redact_with(input, self.rules())
    }

    pub fn detect(&self, input: &str) -> Vec<RedactionFinding> {
        self.redact(input).findings
    }

    /// The raw values behind every finding in `input`, tier 1 and tier 2.
    pub(crate) fn secret_values<'a>(&self, input: &'a str) -> Vec<&'a str> {
        secret_values_with(input, self.rules())
    }

    /// The raw values behind every heuristic finding in `input`.
    pub(crate) fn soft_values<'a>(&self, input: &'a str) -> Vec<&'a str> {
        soft_values_with(input, self.rules())
    }

    pub fn redact_json_with_findings(
        &self,
        value: &serde_json::Value,
    ) -> (serde_json::Value, Vec<RedactionFinding>) {
        let mut findings = Vec::new();
        let out = redact_json_with(value, &|text| self.redact(text), &mut findings);
        (out, findings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flagged(input: &str) -> Redaction {
        Detector::default().redact(input)
    }

    fn assert_flagged(cases: &[(&str, &str)]) {
        for (input, secret) in cases {
            let r = flagged(input);
            assert!(r.count >= 1, "expected a finding for {input:?}");
            assert!(
                !r.text.contains(secret),
                "{secret:?} not covered in {input:?}: {:?}",
                r.text
            );
            assert!(r.findings.iter().all(|f| !f.context.contains(secret)));
        }
    }

    fn assert_not_flagged(cases: &[&str]) {
        for input in cases {
            let r = flagged(input);
            assert_eq!(r.count, 0, "unexpected finding for {input:?}: {:?}", r.text);
        }
    }

    #[test]
    fn should_compile_every_heuristic_rule() {
        assert_eq!(heuristics::RULES.len(), 45);
    }

    #[test]
    fn should_flag_an_all_letter_aws_key_id_as_soft() {
        let r = flagged(concat!("key AKIA", "FAKEFAKEFAKEFAKE here"));

        let tiers: Vec<(&str, bool)> = r
            .findings
            .iter()
            .map(|f| (f.kind.label(), f.hard))
            .collect();
        assert_eq!(tiers, vec![("aws_access_key", false)]);
    }

    #[test]
    fn should_mark_tier_one_findings_hard_and_heuristics_soft() {
        let r = flagged(concat!("AKIA", "FAKEFAKEFAKE2345 and password=hunter2"));

        let tiers: Vec<(&str, bool)> = r
            .findings
            .iter()
            .map(|f| (f.kind.label(), f.hard))
            .collect();
        assert_eq!(
            tiers,
            vec![("aws_access_key", true), ("secret_assignment", false)]
        );
    }

    #[test]
    fn should_flag_connection_strings_aws_secrets_and_bearer_tokens_as_soft() {
        let cases = [
            ("postgres://admin:FakePassw0rd@localhost/db", "FakePassw0rd"),
            ("postgres://u:Fake@Pass@h/db", "Fake@Pass"),
            ("redis://:FakeRedis1@localhost:6379", "FakeRedis1"),
            (
                "mongodb+srv://admin:FakeMongo1@cluster0.example.test/db",
                "FakeMongo1",
            ),
            ("postgres://u:$ecretValue1@h/db", "$ecretValue1"),
            ("postgres://u:Fake{Pass}9@h/db", "Fake{Pass}9"),
            ("postgres://u:password123@h/db", "password123"),
            ("aws_secret_access_key = FakeAwsSecret00", "FakeAwsSecret00"),
            (
                "Authorization: Bearer FAKEfakeFAKEfake1234",
                "FAKEfakeFAKEfake1234",
            ),
            (
                concat!("STRIPE_SECRET_KEY=sk_test_", "FAKEfakeFAKEfake1234"),
                "FAKEfakeFAKEfake1234",
            ),
            (
                concat!("OPENAI=sk-", "FAKEfakeFAKEfake1234FAKEfakeFAKEfake12"),
                "FAKEfakeFAKEfake1234FAKEfakeFAKEfake12",
            ),
            (
                concat!(
                    "-----BEGIN",
                    " PRIVATE KEY-----",
                    "\nMII",
                    "EvQIBADANBgkqhkiG9w0BAQEFAASC\nFAKEfake and more"
                ),
                concat!("MII", "EvQIBADANBgkqhkiG9w0BAQEFAASC"),
            ),
        ];

        for (input, secret) in cases {
            let r = flagged(input);

            assert!(r.count >= 1, "expected a finding for {input:?}");
            assert!(!r.text.contains(secret), "{secret:?} kept in {:?}", r.text);
            assert!(
                r.findings.iter().all(|f| !f.hard),
                "hard finding for {input:?}"
            );
        }
    }

    #[test]
    fn should_not_flag_templated_dsns_digests_or_header_mentions() {
        assert_not_flagged(&[
            r#"url = f"postgresql://{user}:{quote_plus(password)}@{host}:5432/{db}""#,
            r#"f"postgresql+asyncpg://{settings.DB_USER}:{settings.DB_PASSWORD.get_secret_value()}@{settings.DB_HOST}/app""#,
            r#"f"mysql+pymysql://{cfg.user}:{urllib.parse.quote_plus(cfg.password)}@{cfg.host}/{cfg.db}""#,
            r#"$"postgres://{user}:{Uri.EscapeDataString(pw)}@{host}/db""#,
            r#""postgres://\(user):\(password)@\(host):5432/\(db)""#,
            r#""pgsql://$dbUser:$dbPassword@$dbHost/app""#,
            "postgresql://user:[YOUR-PASSWORD]@db.abc.supabase.co:5432/postgres",
            "postgres://user:[password]@host/db",
            "uses: docker://node:20@sha256:1234abcd",
            "skopeo copy docker://alpine:3.19@sha256:51b6abcdef",
            "http://localhost:3000?email=qa.user@example.com",
            concat!(
                "Gotcha: the PEM must start with -----BEGIN",
                " RSA PRIVATE KEY-----",
                " otherwise it throws."
            ),
            "Authorization: Bearer getAccessTokenFromKeycloak() is called",
            r#"curl -H "Authorization: Bearer YOUR_PERSONAL_ACCESS_TOKEN""#,
            "Authorization: Bearer your-personal-access-token",
            "Authorization: Bearer access_token_from_keycloak_login",
            "Authorization: Bearer accessTokenFromLoginResponse",
            r#"boto3.client("s3", aws_access_key_id=accessKeyId, aws_secret_access_key=secretAccessKey)"#,
        ]);
    }

    #[test]
    fn should_flag_generic_assignments_with_expected_kind() {
        let cases = [
            ("LLC_DB_PASS=FakePassw0rd", "secret_assignment"),
            ("password=hunter2", "secret_assignment"),
            ("passwd = fakevalue", "secret_assignment"),
            ("pwd=fakevalue", "secret_assignment"),
            ("SECRET=fakevalue", "secret_assignment"),
            ("GITLAB_TOKEN=fakevaluefake", "secret_assignment"),
            ("api_key: Fake1234", "secret_assignment"),
            ("api-key=fakevalue", "secret_assignment"),
            ("passkey=FakePassw0rd", "secret_assignment"),
            ("Authorization: Bearer fake1234", "bearer_token"),
            (
                "Authorization: Basic dXNlcjpGYWtlUGFzc3cwcmQ=",
                "basic_auth",
            ),
            ("curl -u admin:FakePassw0rd https://x.test", "basic_auth"),
            ("Cookie: session=FAKEfake1234FAKEfake", "cookie"),
            (
                concat!("wJalrXUtnFEMI/K7MDEN", "G/bPxRfiCYFAKEKEY000"),
                "aws_secret_key",
            ),
        ];

        for (input, kind) in cases {
            let r = flagged(input);
            assert!(
                r.text.contains(&format!("[REDACTED:{kind}]")),
                "expected kind {kind} for {input:?}, got {:?}",
                r.text
            );
        }
    }

    #[test]
    fn should_flag_prefixed_provider_tokens_without_a_secret_keyword() {
        let hex64 = "0123456789abcdef".repeat(4);
        let openrouter = format!("sk-or-v1-{hex64}");
        let groq = format!("gsk_{}", &"FAKEfake1234".repeat(5)[..52]);
        let deepseek = format!("sk-{}", "0123456789abcdef".repeat(2));
        let cases = [
            format!("OpenRouter key: {openrouter}"),
            format!("use {openrouter} for openrouter"),
            format!("la key de openrouter es {openrouter}"),
            format!(r#""env": {{"OPENROUTER": "{openrouter}"}}"#),
            format!("Groq key: {groq}"),
            format!("-e GROQ={groq}"),
            format!("DEEPSEEK={deepseek}"),
            format!("use {deepseek} for deepseek"),
        ];

        for input in &cases {
            let r = flagged(input);
            assert!(r.count >= 1, "expected a finding for {input:?}");
            assert!(!r.text.contains("0123456789abcdef"), "{:?}", r.text);
            assert!(!r.text.contains("FAKEfake1234"), "{:?}", r.text);
        }
    }

    #[test]
    fn should_flag_a_high_entropy_value_stated_as_a_key() {
        assert_flagged(&[
            (
                "the key is AbCd1234EfGh5678IjKlMnOp",
                "AbCd1234EfGh5678IjKlMnOp",
            ),
            (
                "Mistral key: Fk3xQ9vLm2PzR7tY1wB8nC4d",
                "Fk3xQ9vLm2PzR7tY1wB8nC4d",
            ),
            (
                "la key de mistral es Fk3xQ9vLm2PzR7tY1wB8nC4d",
                "Fk3xQ9vLm2PzR7tY1wB8nC4d",
            ),
        ]);
        assert_not_flagged(&[
            "the key is to keep tests fast",
            "sort key: createdAt",
            "primary key is user_id",
            "the key is sk-1234-fix-login-redirect-v2 branch",
            concat!(
                "git checkout -b sk-",
                "0123456789abcdef0123456789abcdef-fix"
            ),
        ]);
    }

    #[test]
    fn should_flag_unquoted_prefixed_secrets_that_echo_the_key() {
        assert_flagged(&[
            (
                concat!("MAILGUN_API_KEY=key-", "3ax6xnjp29jd6fds4gc373sgvjxteol0"),
                "3ax6xnjp29jd6fds4gc373sgvjxteol0",
            ),
            (
                concat!("mailgun api_key: key-", "3ax6xnjp29jd6fds4gc373sgvjxteol0"),
                "3ax6xnjp29jd6fds4gc373sgvjxteol0",
            ),
            (
                "API_SECRET=secret-9f8e7d6c5b4a3928170f",
                "9f8e7d6c5b4a3928170f",
            ),
            (
                "RUNNER_TOKEN=token-9f8e7d6c5b4a3928170f",
                "9f8e7d6c5b4a3928170f",
            ),
            ("DB_PASS=pass-9f8e7d6c5b4a", "9f8e7d6c5b4a"),
            ("export ADMIN_PASSWORD=password-2024-prod", "2024-prod"),
        ]);
        assert_not_flagged(&[
            "DB_PASSWORD=db-password",
            "secret: my-k8s-secret-name",
            "API_TOKEN=api-token-v2",
            "REDIS_PASSWORD=redis-password-1",
        ]);
    }

    #[test]
    fn should_flag_pascal_case_passwords_that_echo_the_key() {
        assert_flagged(&[
            ("password=FakePass", "FakePass"),
            ("password: FakePassword", "FakePassword"),
            ("DB_PASSWORD=MyDbPass", "MyDbPass"),
            ("client_secret=FakeClientSecret", "FakeClientSecret"),
            ("api_key=FakeApiKey", "FakeApiKey"),
            ("ROOT_PASSWORD=RootPass", "RootPass"),
        ]);
    }

    #[test]
    fn should_flag_credentials_in_markdown() {
        assert_flagged(&[
            ("Password: `s3cretPass`", "s3cretPass"),
            (
                "## Credentials\nuser: admin\npassword: `FakePass1`",
                "FakePass1",
            ),
            ("- **Password**: `Fakepass99`", "Fakepass99"),
            ("**Password:** hunter22x", "hunter22x"),
            ("| password | Fake1234 |", "Fake1234"),
        ]);
    }

    #[test]
    fn should_flag_lowercase_secrets_in_prose() {
        assert_flagged(&[
            (
                "Login with the password=letmein for the admin account",
                "letmein",
            ),
            ("the password: letmein for the admin account", "letmein"),
            (
                "We rotated the secret=supersecretvalue in the vault",
                "supersecretvalue",
            ),
            (
                "the api_key=fakevaluelowercase is set in the env for the build",
                "fakevaluelowercase",
            ),
            ("set the token=ghost on the client", "ghost"),
            ("The password for root is FakePw1234", "FakePw1234"),
        ]);
    }

    #[test]
    fn should_flag_quoted_passwords_passed_to_cli_tools() {
        assert_flagged(&[
            ("sshpass -p \"FakePw12\" ssh host", "FakePw12"),
            ("sshpass -p 'Fake Pass 1' ssh host", "Fake Pass 1"),
            ("redis-cli -a \"FakeRedis1\" ping", "FakeRedis1"),
            ("mysql -u root -p'FakePw12' mydb", "FakePw12"),
            ("mysql -u root -p \"FakePw12\" mydb", "FakePw12"),
            ("sshpass -p FakePass123 ssh user@host", "FakePass123"),
            ("redis-cli -a FakePass123 ping", "FakePass123"),
        ]);
    }

    #[test]
    fn should_flag_arrow_walrus_and_run_on_keys() {
        assert_flagged(&[
            ("'password' => 'Fak3Passw0rd',", "Fak3Passw0rd"),
            (r#":password => "Fak3Passw0rd""#, "Fak3Passw0rd"),
            (r#"dbPassword := "Fak3Passw0rd""#, "Fak3Passw0rd"),
            ("token := Fak3Passw0rd", "Fak3Passw0rd"),
            ("AUTHTOKEN=Zx81kq9Lm2Pq", "Zx81kq9Lm2Pq"),
            ("SECRETKEY=Zx81kq9Lm2Pq", "Zx81kq9Lm2Pq"),
            ("APITOKEN=fakevalue12", "fakevalue12"),
            ("DBSECRET=fakevalue12", "fakevalue12"),
            (
                "ngrok config add-authtoken 2FakeAbcDef1234567890FakeToken",
                "2FakeAbcDef1234567890FakeToken",
            ),
        ]);
    }

    #[test]
    fn should_flag_spanish_and_qualified_prose_credentials() {
        assert_flagged(&[
            ("contraseña: FakePassw0rd!23", "FakePassw0rd!23"),
            ("la contraseña es FakePassw0rd23", "FakePassw0rd23"),
            ("clave: FakePassw0rd23", "FakePassw0rd23"),
            ("contraseña: FakeClave99", "FakeClave99"),
            ("la clave secreta es FakeClave99", "FakeClave99"),
            ("secreto: FakeSecret99", "FakeSecret99"),
            ("Password for staging: FakePassw0rd!23", "FakePassw0rd!23"),
            ("password del admin: FakePassw0rd23", "FakePassw0rd23"),
            ("password (staging): FakePassw0rd23", "FakePassw0rd23"),
            (
                "Client Secret for legal-dev realm: Fk3xQ9vLm2PzR7tY1wB8nC4d",
                "Fk3xQ9vLm2PzR7tY1wB8nC4d",
            ),
            (
                "client secret is Fk3xQ9vLm2PzR7tY1wB8nC4d",
                "Fk3xQ9vLm2PzR7tY1wB8nC4d",
            ),
            (
                "the api key is Fk3xQ9vLm2PzR7tY1wB8nC4d",
                "Fk3xQ9vLm2PzR7tY1wB8nC4d",
            ),
            (
                "token is Fk3xQ9vLm2PzR7tY1wB8nC4d",
                "Fk3xQ9vLm2PzR7tY1wB8nC4d",
            ),
            ("password FakePassw0rd23", "FakePassw0rd23"),
            ("DB_PASS FakePassw0rd23", "FakePassw0rd23"),
            ("Login with admin / FakePassw0rd23", "FakePassw0rd23"),
            ("Password - FakePw1234", "FakePw1234"),
            ("credentials admin:FakePw55", "FakePw55"),
        ]);
    }

    #[test]
    fn should_not_flag_spanish_and_qualified_prose_without_a_credential_shape() {
        assert_not_flagged(&[
            "la clave es entender el flujo",
            "la contraseña es obligatoria",
            "the token is expired",
            "password for staging: rotated",
            "password (staging): required",
            "the api key is stored in the vault",
            "the password field is required",
            "login with admin / admin",
            "credentials: ServiceAccountCredentials",
        ]);
    }

    #[test]
    fn should_keep_the_closing_backtick_of_inline_code() {
        assert_eq!(
            flagged("Remember: `export DB_PASSWORD=letmein` before").text,
            "Remember: `export DB_PASSWORD=[REDACTED:secret_assignment]` before"
        );
    }

    #[test]
    fn should_flag_capability_urls_under_secret_keys() {
        assert_flagged(&[(
            "WEBHOOK_SECRET=https://hooks.example.com/hook/9f8a7b6c5d4e3f2a1b0c",
            "9f8a7b6c5d4e3f2a1b0c",
        )]);
    }

    #[test]
    fn should_flag_less_common_credential_formats() {
        assert_flagged(&[
            (
                "machine api.example.com login fake password Fak3Passw0rd",
                "Fak3Passw0rd",
            ),
            ("<password>Fak3Passw0rd</password>", "Fak3Passw0rd"),
            (
                r#"<add key="ApiKey" value="Fak3Passw0rd123"/>"#,
                "Fak3Passw0rd123",
            ),
            ("client_secret fakeFake1234", "fakeFake1234"),
            ("docker login -u fake -p fakefakefake", "fakefakefake"),
            ("password: |\n    FakePass123", "FakePass123"),
            ("- name: DB_PASSWORD\n  value: FakePass123", "FakePass123"),
            (
                "mnemonic: test test test test test test test test test test test junk",
                "test junk",
            ),
            ("password: correct horse battery staple", "horse battery"),
        ]);
    }

    #[test]
    fn should_not_flag_common_code_and_config_references() {
        assert_not_flagged(&[
            "password = config['db']['password']",
            "GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}",
            "password=${{ secrets.X }}",
            "MasterUserPassword: !Ref DBPassword",
            "password: !Sub '{{resolve:secretsmanager:FakeSecret:SecretString:password}}'",
            "secret: configService.getOrThrow<string>('JWT_SECRET'),",
            "const apiKey = config.get<string>('OPENAI_API_KEY');",
            "password: this.configService.get<string>('DB_PASSWORD'),",
            "self.token = token",
            "this.password = password",
            "sort_key=createdAt",
            "SECRET_ARN=arn:aws:secretsmanager:us-east-1:123456789012:secret:fake-db-AbCdEf",
            "token: ReturnType<typeof useAuth>",
            "password: hashedPassword",
            "password_confirmation: password",
            "credentials: ServiceAccountCredentials",
            "password=${DB_PASSWORD:-postgres}",
            "secret_key_base: <%= ENV[\"SECRET_KEY_BASE\"] %>",
            "API_TOKEN=https://api.example.test/v1/tokens",
            "Password: Updated in vault",
            "permissions:\n  id-token: write\n  contents: read",
            "docker run -p 8080:8080 image",
            "max_tokens=4096",
        ]);
    }

    #[test]
    fn should_include_redaction_and_detection_extra_patterns() {
        let detector = Detector::from_config(
            &RedactionConfig {
                enabled: false,
                extra_patterns: vec!["FAKEINTERNAL-[0-9]{6}".into()],
            },
            &DetectionConfig {
                extra_patterns: vec!["FAKEDETECT-[0-9]{4}".into()],
            },
        );

        let r = detector.redact("FAKEINTERNAL-123456 FAKEDETECT-1234");

        let tiers: Vec<bool> = r.findings.iter().map(|f| f.hard).collect();
        assert_eq!(tiers, vec![true, false]);
        assert_eq!(r.text, "[REDACTED:custom] [REDACTED:custom]");
    }

    #[test]
    fn should_keep_query_parameters_after_a_flagged_value() {
        assert_eq!(
            flagged("client_secret=Fak3Passw0rd&grant_type=client_credentials").text,
            "client_secret=[REDACTED:secret_assignment]&grant_type=client_credentials"
        );
    }

    #[test]
    fn should_cover_whole_value_with_unbalanced_quote_or_separators() {
        assert_eq!(
            flagged(r#"password=ab"Fake9Secret next"#).text,
            "password=[REDACTED:secret_assignment] next"
        );
        assert_eq!(
            flagged("password=abc,FakePassw0rd;x next").text,
            "password=[REDACTED:secret_assignment] next"
        );
        assert_eq!(
            flagged(r#"{\"password\": \"FakePassw0rd\"}"#).text,
            r#"{\"password\": \"[REDACTED:secret_assignment]\"}"#
        );
    }
}
