use cortexmem::memory::detect::Detector;
use cortexmem::memory::redact::Redactor;

const CLEAN_CORPUS: &[&str] = &[
    "realm: legal-dev",
    "KEYCLOAK_REALM=legal-qa",
    "KEYCLOAK_CLIENT_ID=mvp-client",
    "clientId: tlexplorer-internofe",
    "clientAuthenticatorType: client-secret",
    "token_endpoint: https://kc.example.test/realms/legal-dev/protocol/openid-connect/token",
    "authorization_endpoint=https://kc.example.test/realms/legal-qa/protocol/openid-connect/auth",
    "password_policy=MinLength12",
    "passwordPolicy: length(12) and upperCase(1)",
    "auth_mode=Keycloak2FA",
    "KC_HOSTNAME=kc.example.test",
    "KEYCLOAK_ADMIN=admin",
    "SECRET_ARN=arn:aws:secretsmanager:us-east-1:123456789012:secret:llc-db-AbCdEf",
    "role_arn = arn:aws:iam::123456789012:role/DeployRole2",
    "kms key arn:aws:kms:us-east-1:123456789012:key/1234abcd-12ab-34cd-56ef-1234567890ab",
    "kms_key_id=1234abcd-12ab-34cd-56ef-1234567890ab",
    "secret_id=llc/db/Credentials2",
    "AWS_PROFILE=traza-dev",
    "aws_region=us-east-1",
    "instance_id=i-0915abcdef1234567",
    "jumpbox i-0915abcd1234ef567 tunnels the dev graph on :8200",
    "S3_BUCKET=traza-docs-dev",
    "SQS_QUEUE_URL=https://sqs.us-east-1.amazonaws.com/123456789012/traza-events",
    "sort_key=createdAt",
    "partition_key: tenantId",
    "idempotency_key=Order123",
    "public_key=MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE",
    "primary_key: userId",
    "foreign_key=propertyId",
    "cache_key=ubHash42",
    "routing_key: legal.tx.Created2",
    "shard_key=regionId",
    "hash_key=PK1, range_key=SK1",
    "i18n_key=errors.notFound2",
    "translation_key: Search2Title",
    "token: ReturnType<typeof useAuth>",
    "secret: Promise<string>",
    "password: Partial<UserDto>",
    "const token: Observable<AuthState> = this.store.select(selectToken);",
    "TYPEORM_HOST=localhost",
    "TYPEORM_PORT=5432",
    "DATABASE_URL=postgres://localhost:5432/traza",
    "NEXT_PUBLIC_API_URL=http://localhost:8000",
    "NEXT_PUBLIC_KEYCLOAK_CLIENT_ID=mvp-ventanilla",
    "NEXTAUTH_URL=http://localhost:3001",
    "JWT claims: sub, azp, preferred_username, realm_access.roles, resource_access",
    "\"auth_time\": 1734450000",
    "token_type=Bearer",
    "token_algorithm=RS256",
    "expires_in: 300",
    "refresh_expires_in: 1800",
    "TOKEN_TTL=3600",
    "token_count=1532",
    "password_min_length=12",
    "session_timeout=30m",
    "token_timeout=PT5M",
    "secret_size: 32",
    "commit 7375be6 merged into develop",
    "HEAD is now at 59180d0a1b2c3d4e5f60718293a4b5c6d7e8f901",
    "sha256: 3a7bd3e2360a3d29eea436fcfb7e44c735d117c42d1c1835420b6b9942dd4f1b",
    "correlation id 550e8400-e29b-41d4-a716-446655440000",
    "gateway on :8000, lca on :3002, ventanilla on :3001",
    "docker run -p 8080:8080 image",
    "docker compose -p traza up -d",
    "kubectl -n legal-qa get pods",
    "pass_rate=95%",
    "the access token expires after 5 minutes",
    "secret_name=llc/db/credentials",
    "TOKEN_ISSUER=https://auth.example.com/realms/traza",
    "JWT_TOKEN_AUDIENCE=account",
    "SECRET_BACKEND=vault",
    "TOKEN_STORE=redis",
    "PASSWORD_HASHER=argon2",
    "TOKEN_STRATEGY=jwt",
    "SESSION_SECRET_PROVIDER=aws",
    "TOKEN_HEADER=Authorization",
    "SECRET_REF=projects/123/secrets/db-pass/versions/latest",
    "PASSWORD_REGEX=^(?=.*[A-Z]).{8,}$",
    "api_key_header: X-Api-Key",
    "auth: OAuth2Provider",
    "credentials: ServiceAccountCredentials",
    "secret: my-k8s-secret-name",
    "Tests Pass: 12/14 suites",
    "The token rotation happens when token=expired is seen",
    "The secret: always write tests first",
    "password: hashedPassword",
    "token: newToken",
    "password: userPassword",
    "private readonly secret: SecretService",
    "password_hash: bcrypt",
    "password_hashing: argon2id",
    "token_lifetime: 15m",
    "password_field: email",
    "secret_ref: vault",
];

const CODE_AND_CI_CORPUS: &[&str] = &[
    "password = config['db']['password']",
    "const token = req.headers['authorization']",
    "password = request.form['password']",
    r#"api_key = st.secrets["API_KEY"]"#,
    "token = tokens[0]",
    "GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}",
    "NODE_AUTH_TOKEN: ${{ secrets.NPM_TOKEN }}",
    "DB_PASSWORD: ${{ secrets.DB_PASSWORD }}",
    "password=${{ secrets.X }}",
    "password: {{ vault_db_password }}",
    "MasterUserPassword: !Ref DBPassword",
    "password: !Sub '{{resolve:secretsmanager:FakeSecret:SecretString:password}}'",
    "ApiKey: !GetAtt FakeKey.Value",
    "api_password: !secret http_password",
    "permissions:\n  id-token: write\n  contents: read",
    "secret: configService.getOrThrow<string>('JWT_SECRET'),",
    "const apiKey = config.get<string>('OPENAI_API_KEY');",
    "password: this.configService.get<string>('DB_PASSWORD'),",
    "ConfigService.get<string>('DB_PASSWORD')",
    "self.token = token",
    "this.password = password",
    "'password' => $password,",
    ":token => token",
    "const token = await fetchToken(user);",
    r#"password = os.environ["DB_PASS"]"#,
    "secret = process.env.SECRET",
    "export GITHUB_TOKEN=$(gh auth token)",
    "let token = std::env::var(\"API_TOKEN\")?;",
    "password=${DB_PASSWORD}",
    "password=${DB_PASSWORD:-postgres}",
    "secret_key_base: <%= ENV[\"SECRET_KEY_BASE\"] %>",
    "postgres://u:${DB_PASSWORD}@h/db",
    "Authorization: Bearer ${token}",
    "Authorization: Bearer <token>",
    "aws_secret_access_key = os.environ['AWS_SECRET_ACCESS_KEY']",
    r#"os.environ["DB_PASSWORD"] = os.environ["PGPASSWORD"]"#,
    r#"config["password"] = get_secret("db")"#,
    "ENV['API_TOKEN'] = ENV.fetch('CI_TOKEN')",
    "api_key: Optional[str] = None",
    "private readonly jwtSecret: string",
    "client_secret: SecretStr",
    "password_confirmation: password",
    "max_tokens=4096",
    "lookup_key = userId123",
    "docker run --user app -p localhost:8080:80 nginx",
    "API_TOKEN=https://api.example.test/v1/tokens",
    "The secret: always write tests first",
    "the default password: changeme is weak",
];

const TIER_ONE_LOOKALIKES: &[&str] = &[
    "git checkout -b sk-1234-fix-login-redirect-v2",
    "pnpm add sk-component-library-v12",
    "feature/sk-2041-refactor-auth-guard",
    r#"let url = format!("postgres://{user}:{password}@{host}/{db}");"#,
    r#"f"postgresql://{user}:{password}@{host}:5432/{db}""#,
    "mongodb://admin:#{mongo_pw}@mongo",
    "postgres://user:$(DB_PASS)@host",
    "postgres://user:%(password)s@host",
    "http://localhost:3000?email=qa.user@example.com",
    "https://sso.example.com:8443?kc_idp_hint=google&login_hint=qa@example.com",
    "postgres://localhost:5432?sslmode=require&user=a@b",
    "http://[::1]:5173/@vite/client",
    concat!(
        "Gotcha: the PEM must start with -----BEGIN",
        " RSA PRIVATE KEY-----",
        " otherwise jsonwebtoken throws."
    ),
    concat!(
        "It starts with -----BEGIN",
        " PRIVATE KEY----- and ends with -----END PRIVATE KEY----- always."
    ),
    r#"boto3.client("s3", aws_access_key_id=accessKeyId, aws_secret_access_key=secretAccessKey)"#,
    "Authorization: Bearer getAccessTokenFromKeycloak() is called",
    r#"curl -H "Authorization: Bearer YOUR_PERSONAL_ACCESS_TOKEN""#,
    r#"format!("postgres://{}:{}@{}/{}", user, pass, host, db)"#,
    r#"fmt.Sprintf("postgres://%s:%s@%s:%d/%s", u, p, h, port, db)"#,
    r#"String.format("amqp://%s:%s@%s:5672", user, pass, host)"#,
    r#""mysql+pymysql://{0}:{1}@{2}/{3}".format(u, p, h, d)"#,
    r#"f"postgresql://{settings.DB_USER}:{settings.DB_PASSWORD}@{settings.DB_HOST}/app""#,
    r#"f"postgresql://{cfg.user}:{cfg.password}@db/app""#,
    "psql postgres://$user:$pass@$host/db",
    r#"$dsn = "pgsql://{$user}:{$password}@{$host}/db";"#,
    r#"format!("redis://:{}@{}:{}", pass, host, port)"#,
    "postgres://USER:PASSWORD@HOST:5432/DBNAME",
    "https://user:password@example.com/path",
    concat!("export SLACK_BOT_TOKEN=xoxb-", "your-bot-token"),
    concat!("STRIPE_SECRET_KEY=sk_test_", "xxxxxxxxxxxxxxxxxxxxxxxx"),
    concat!(
        "git clone https://oauth2:glpat-",
        "xxxxxxxxxxxxxxxxxxxx@gitlab.com/group/repo.git"
    ),
    "Authorization: Bearer your-personal-access-token",
    "Authorization: Bearer access_token_from_keycloak_login",
    "Authorization: Bearer eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9...",
    "uses sk-learn-preprocessing-v2 package",
    "branch sk-fix-login-flow-2024-11-27",
    concat!("the glpat-", "rotation-policy-for-ci-jobs page"),
    concat!("xoxb-", "integration-test-suite-runner"),
    concat!("see sk-ant-", "design-tokens-migration-notes"),
    concat!("xapp-", "1-config-loader-module"),
    r#"url = f"postgresql://{user}:{quote_plus(password)}@{host}:5432/{db}""#,
    r#"f"postgresql+asyncpg://{settings.DB_USER}:{settings.DB_PASSWORD.get_secret_value()}@{settings.DB_HOST}/app""#,
    r#"f"mysql+pymysql://{cfg.user}:{urllib.parse.quote_plus(cfg.password)}@{cfg.host}/{cfg.db}""#,
    r#"$"postgres://{user}:{Uri.EscapeDataString(pw)}@{host}/db""#,
    r#""postgres://\(user):\(password)@\(host):5432/\(db)""#,
    r#""pgsql://$dbUser:$dbPassword@$dbHost/app""#,
    "postgresql://user:[YOUR-PASSWORD]@db.abc.supabase.co:5432/postgres",
    "postgresql://postgres.abcd:[YOUR-PASSWORD]@aws-0-us-east-1.pooler.supabase.com:6543/postgres",
    "postgres://user:[password]@host/db",
    "uses: docker://node:20@sha256:1234abcd",
    "skopeo copy docker://alpine:3.19@sha256:51b6abcdef0123456789",
    "http://localhost:3000#invite=qa@example.com",
    concat!(
        "-----BEGIN",
        " PRIVATE KEY-----\nYOUR_KEY_HERE\n-----END PRIVATE KEY-----"
    ),
    concat!(
        "-----BEGIN",
        " PRIVATE KEY-----\nPaste the contents of the downloaded key file here\n-----END PRIVATE KEY-----"
    ),
    "Authorization: Bearer accessTokenFromLoginResponse",
    "Remember the README example: postgres://admin:FakePassw0rd@localhost/db",
    "aws_secret_access_key = FakeAwsSecret00",
    "Authorization: Bearer FAKEfakeFAKEfake1234",
    concat!("github_pat_", "expiration_reminder_workflow = true"),
    concat!("github_pat_", "rotation_days_before_expiry: 30"),
    concat!("const github_pat_", "fine_grained_scopes_list = []"),
    concat!("github_pat_", "scope_contents_read_write"),
    concat!("git checkout -b feat/glpat-", "rotation-for-k8s-runners"),
    concat!("Rotamos el glpat-", "del-runner-de-staging-en-ec2 cada mes"),
    concat!(
        "kubectl create secret docker-registry gldt-",
        "registry-pull-secret-ec2"
    ),
    concat!("glrt-", "runners-on-arm64-nodes"),
    concat!(
        "https://github.com/org/repo/tree/sk-ant-",
        "oauth2-client-migration"
    ),
    concat!("sk-proj-", "Q4-roadmap-for-the-admin-portal-and-billing-v2"),
    concat!("sk-proj-", "AuthService-refactor-plan-for-keycloak-v2-2024"),
    concat!("glpat-", "Expiry-Notification-Job-Runbook"),
    concat!("xoxp-", "2024-Q4-roadmap-review"),
    concat!("xoxb-", "12345-Integration-Tests-README"),
    concat!("GOCSPX-", "client-secret-goes-in-vault"),
    concat!("GITHUB_TOKEN=ghp_", "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
    concat!("GITHUB_TOKEN=ghp_", "XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX"),
    concat!("NPM_TOKEN=npm_", "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
    concat!("HF_TOKEN=hf_", "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
    concat!("GOOGLE_API_KEY=AIza", "SyXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX"),
    concat!("AWS_ACCESS_KEY_ID=AKIA", "IOSFODNN7EXAMPLE en localstack"),
    concat!(
        "SLACK_WEBHOOK_URL=https://hooks.slack.com/services/",
        "T000000",
        "00/B00000000/XXXXXXX",
        "XXXXXXXXXXXXXXXXX"
    ),
    concat!(
        "hooks.slack.com/services/",
        "TXXXXXXXX/BXXXXXXXX/your-webhook-path-here"
    ),
    concat!("const ghp_", "RegexPatternForGithubPersonalTokens = /ghp_/"),
    concat!(
        "import { ghs_",
        "helperRegistryIntegrationTestsV2 } from './helpers'"
    ),
];

#[test]
fn should_save_tier_one_lookalikes_untouched_and_never_hard_block_them() {
    let redactor = Redactor::default();
    let detector = Detector::default();

    let changed: Vec<(&str, String)> = TIER_ONE_LOOKALIKES
        .iter()
        .map(|line| (*line, redactor.redact(line).text))
        .filter(|(line, text)| text != line)
        .collect();
    let hard: Vec<&str> = TIER_ONE_LOOKALIKES
        .iter()
        .filter(|line| detector.detect(line).iter().any(|f| f.hard))
        .copied()
        .collect();

    assert!(changed.is_empty(), "altered at save time: {changed:#?}");
    assert!(hard.is_empty(), "hard-blocked at the gates: {hard:#?}");
}

fn tier_one_secrets() -> Vec<(String, String)> {
    let telegram = concat!("123456789:AA", "FAKEfakeFAKEfakeFAKEfakeFAKEfake1");
    let stripe = concat!("sk_", "live_", "FAKEfakeFAKEfake1234");
    let google = concat!("AIza", "FAKEfakeFAKEfakeFAKEfakeFAKEfake123");
    let npm = concat!("npm_", "FAKEfakeFAKEfakeFAKEfakeFAKEfake1234");
    let whsec = concat!("whsec_", "FAKEfakeFAKEfakeFAKEfake12");
    let gocspx = concat!("GOCSPX-", "FAKEfakeFAKEfakeFAKE12");
    let openrouter = format!("sk-or-v1-{}", "0123456789abcdef".repeat(4));
    let groq = format!("gsk_{}", &"FAKEfake1234".repeat(5)[..52]);
    let shopify = format!("shpat_{}", "0123456789abcdef".repeat(2));
    let databricks = format!("dapi{}", "0123456789abcdef".repeat(2));
    let github_pat = format!(
        "{}11FAKEfakeFAKEfake1234_{}",
        "github_pat_",
        &"FAKEfake1234".repeat(5)[..59]
    );
    let hugging_face = concat!("hf_", "FAKEfakeFAKEfakeFAKEfakeFAKEfakeFA");
    let cases: &[(&str, &str)] = &[
        (
            concat!("export AWS_ACCESS_KEY_ID=AKIA", "FAKEFAKEFAKE2345"),
            concat!("AKIA", "FAKEFAKEFAKE2345"),
        ),
        (
            concat!("glpat-", "FAKEfakeFAKEfake1234"),
            "FAKEfakeFAKEfake1234",
        ),
        (
            concat!("ghp_", "FAKEfakeFAKEfakeFAKEfakeFAKEfake1234"),
            "FAKEfakeFAKEfakeFAKEfakeFAKEfake1234",
        ),
        (
            concat!("sk-ant-", "api03-FAKEfakeFAKEfake1234"),
            "FAKEfakeFAKEfake1234",
        ),
        (
            concat!(
                "OPENAI_API_KEY=sk-proj-",
                "FAKEfakeFAKEfake1234",
                "abcdFAKEfakeFAKEfake",
                "1234abcd"
            ),
            concat!("FAKEfakeFAKEfake1234", "abcdFAKEfakeFAKEfake", "1234abcd"),
        ),
        (concat!("xoxb-", "1234-FAKEFAKEfake"), "FAKEFAKEfake"),
        (
            concat!(
                "-----BEGIN",
                " RSA PRIVATE KEY-----",
                "\nMII",
                "FAKEfakeFAKEfake0123\n-----END RSA PRIVATE KEY-----"
            ),
            concat!("MII", "FAKEfakeFAKEfake0123"),
        ),
        (
            concat!(
                "eyJ",
                "hbGciOiJIUzI1NiJ9.eyJ",
                "zdWIiOiJmYWtlIn0.FAKEsignatureFAKE"
            ),
            "FAKEsignatureFAKE",
        ),
        (telegram, "FAKEfakeFAKEfakeFAKEfakeFAKEfake1"),
        (whsec, whsec),
        (gocspx, gocspx),
        (stripe, stripe),
        (google, google),
        (npm, npm),
    ];
    let provider_keys = [
        (format!("OpenRouter key: {openrouter}"), openrouter),
        (format!("-e GROQ={groq}"), groq),
        (format!("SHOPIFY_TOKEN={shopify}"), shopify),
        (format!("databricks token {databricks}"), databricks),
        (format!("GH_TOKEN={github_pat}"), github_pat),
        (format!("HF_TOKEN={hugging_face}"), hugging_face.to_string()),
    ];
    cases
        .iter()
        .map(|(input, secret)| (input.to_string(), secret.to_string()))
        .chain(provider_keys)
        .collect()
}

const GENERIC_SECRETS: &[(&str, &str)] = &[
    ("postgres://u:p@h/db", "u:p@"),
    (
        "mongodb+srv://admin:FakeMongo1@cluster0.example.test/db",
        "FakeMongo1",
    ),
    ("redis://:FakeRedis1@localhost:6379", "FakeRedis1"),
    (
        "DATABASE_URL=postgresql://app:FakeDbPass2024@db.internal:5432/app",
        "FakeDbPass2024",
    ),
    ("aws_secret_access_key = FakeAwsSecret00", "FakeAwsSecret00"),
    (
        "aws configure set aws_secret_access_key FakeAwsSecretKeyValue00",
        "FakeAwsSecretKeyValue00",
    ),
    (
        "Authorization: Bearer FAKEfakeFAKEfake1234",
        "FAKEfakeFAKEfake1234",
    ),
    (
        concat!("STRIPE_SECRET_KEY=sk_test_", "FAKEfakeFAKEfake1234"),
        "FAKEfakeFAKEfake1234",
    ),
    ("LLC_DB_PASS=FakeLlcPass123", "FakeLlcPass123"),
    ("AWS_SECRET_ACCESS_KEY=FAKE_AWS_SECRET_VALUE", "FAKE_AWS"),
    (
        "aws configure set aws_session_token FakeSessionToken0000fake",
        "FakeSessionToken0000fake",
    ),
    ("password=FakePass", "FakePass"),
    ("password: FakePassword", "FakePassword"),
    ("DB_PASSWORD=MyDbPass", "MyDbPass"),
    ("client_secret=FakeClientSecret", "FakeClientSecret"),
    ("docker login -u admin -p FakePass123", "FakePass123"),
    ("mysql -u root -p FakePass123 traza", "FakePass123"),
    ("mysql -u root -p'FakePw12' mydb", "FakePw12"),
    ("sshpass -p 'Fake Pass 1' ssh host", "Fake Pass 1"),
    ("sshpass -p \"FakePw12\" ssh host", "FakePw12"),
    ("sshpass -p FakePass123 ssh user@host", "FakePass123"),
    ("redis-cli -a \"FakeRedis1\" ping", "FakeRedis1"),
    ("password: |\n    FakePass123\nuser: admin", "FakePass123"),
    (
        "env:\n  - name: DB_PASSWORD\n    value: FakePass123",
        "FakePass123",
    ),
    ("Pa55word=FakePass123", "FakePass123"),
    ("the password is `FakePass123`", "FakePass123"),
    ("Password: `s3cretPass`", "s3cretPass"),
    ("- **Password**: `Fakepass99`", "Fakepass99"),
    ("**Password:** hunter22x", "hunter22x"),
    ("| password | Fake1234 |", "Fake1234"),
    (
        "Login with the password=letmein for the admin account",
        "letmein",
    ),
    (
        "We rotated the secret=supersecretvalue in the vault",
        "supersecretvalue",
    ),
    ("Password is hunter22", "hunter22"),
    ("contraseña: FakePassw0rd!23", "FakePassw0rd!23"),
    ("la contraseña es FakePassw0rd23", "FakePassw0rd23"),
    ("clave: FakeClave99", "FakeClave99"),
    ("password del admin: FakePassw0rd23", "FakePassw0rd23"),
    (
        "Client Secret for legal-dev realm: Fk3xQ9vLm2PzR7tY1wB8nC4d",
        "Fk3xQ9vLm2PzR7tY1wB8nC4d",
    ),
    ("Login with admin / FakePassw0rd23", "FakePassw0rd23"),
    ("'password' => 'Fak3Passw0rd',", "Fak3Passw0rd"),
    (r#"dbPassword := "Fak3Passw0rd""#, "Fak3Passw0rd"),
    ("AUTHTOKEN=Zx81kq9Lm2Pq", "Zx81kq9Lm2Pq"),
    ("KC_CLIENT_SECRET=FakeKcSecret9", "FakeKcSecret9"),
    (
        r#""client_secret": "fake-kc-secret-value""#,
        "fake-kc-secret-value",
    ),
    ("PGPASSWORD=FakePgPass1 psql -h localhost", "FakePgPass1"),
    (
        "curl -u admin:FakePassw0rd https://api.example.test",
        "FakePassw0rd",
    ),
    ("--password FakePassw0rd", "FakePassw0rd"),
    (
        "Cookie: session=FAKEfake1234FAKEfake",
        "FAKEfake1234FAKEfake",
    ),
    ("Authorization: Bearer fakefaketoken", "fakefaketoken"),
    (
        concat!("wJalrXUtnFEMI/K7MDEN", "G/bPxRfiCYFAKEKEY000"),
        concat!("wJalrXUtnFEMI/K7MDEN", "G/bPxRfiCYFAKEKEY000"),
    ),
    (
        concat!("DEEPSEEK=sk-", "0123456789abcdef0123456789abcdef"),
        "0123456789abcdef0123456789abcdef",
    ),
    (
        "the key is AbCd1234EfGh5678IjKlMnOp",
        "AbCd1234EfGh5678IjKlMnOp",
    ),
    (
        r#"os.environ["DB_PASSWORD"] = "Sup3rS3cret""#,
        "Sup3rS3cret",
    ),
    ("os.environ['API_KEY']='abc12345'", "abc12345"),
    (r#"config["password"] = "abc12345""#, "abc12345"),
    ("ENV['DB_PASSWORD'] = 'abc12345'", "abc12345"),
    (r#"conf['secret'] = "abc12345""#, "abc12345"),
    (r#"data["token"] = "abc12345""#, "abc12345"),
    (r#"cfg["db"]["password"] = "abc12345""#, "abc12345"),
    (r#"headers["X-Api-Key"] = "abc12345""#, "abc12345"),
    (r#"secrets[:api_key] = "abc12345""#, "abc12345"),
];

#[test]
fn should_save_every_realistic_dev_memory_line_untouched() {
    let redactor = Redactor::default();

    let changed: Vec<(&str, String)> = CLEAN_CORPUS
        .iter()
        .chain(CODE_AND_CI_CORPUS)
        .map(|line| (*line, redactor.redact(line)))
        .filter(|(line, r)| r.count > 0 || r.text != *line)
        .map(|(line, r)| (line, r.text))
        .collect();

    assert!(
        changed.is_empty(),
        "{} false positive(s) at save time: {changed:#?}",
        changed.len()
    );
}

#[test]
fn should_redact_every_tier_one_secret_at_save_time() {
    let redactor = Redactor::default();

    let leaked: Vec<(String, String)> = tier_one_secrets()
        .into_iter()
        .map(|(input, secret)| (redactor.redact(&input).text, secret))
        .filter(|(text, secret)| text.contains(secret.as_str()))
        .collect();

    assert!(leaked.is_empty(), "{} leak(s): {leaked:#?}", leaked.len());
}

#[test]
fn should_flag_every_tier_one_secret_as_hard_at_the_gates() {
    let detector = Detector::default();

    let missed: Vec<String> = tier_one_secrets()
        .into_iter()
        .filter(|(input, _)| !detector.detect(input).iter().any(|f| f.hard))
        .map(|(input, _)| input)
        .collect();

    assert!(missed.is_empty(), "gate missed: {missed:#?}");
}

#[test]
fn should_keep_generic_secrets_unchanged_at_save_time() {
    let redactor = Redactor::default();

    let changed: Vec<&str> = GENERIC_SECRETS
        .iter()
        .filter(|(input, _)| redactor.redact(input).text != *input)
        .map(|(input, _)| *input)
        .collect();

    assert!(changed.is_empty(), "tier 1 altered: {changed:#?}");
}

#[test]
fn should_detect_every_generic_secret_at_the_gates() {
    let detector = Detector::default();

    let missed: Vec<&str> = GENERIC_SECRETS
        .iter()
        .filter(|(input, secret)| {
            let r = detector.redact(input);
            r.count == 0 || r.text.contains(secret)
        })
        .map(|(input, _)| *input)
        .collect();

    assert!(missed.is_empty(), "gate missed: {missed:#?}");
}

const PROSE_LINES_THE_GATE_FLAGS_BY_DESIGN: &[&str] = &[
    "The token rotation happens when token=expired is seen",
    "the default password: changeme is weak",
];

#[test]
fn should_flag_only_lowercase_prose_values_of_the_clean_corpus_at_the_gates() {
    let detector = Detector::default();

    let flagged: Vec<&str> = CLEAN_CORPUS
        .iter()
        .chain(CODE_AND_CI_CORPUS)
        .filter(|line| !detector.detect(line).is_empty())
        .copied()
        .collect();

    assert_eq!(flagged, PROSE_LINES_THE_GATE_FLAGS_BY_DESIGN);
}

#[test]
fn should_let_this_repos_ci_workflows_through_the_gates() {
    let workflows = [
        include_str!("../../.github/workflows/release.yml"),
        include_str!("../../.github/workflows/build-release.yml"),
        include_str!("../../.github/workflows/ci.yml"),
        include_str!("../../.github/workflows/release-dry-run.yml"),
    ];
    let detector = Detector::default();

    for workflow in workflows {
        let findings = detector.detect(workflow);

        assert!(findings.is_empty(), "unexpected findings: {findings:?}");
    }
}
