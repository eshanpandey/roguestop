"""Changes to live systems (shell/live.py). Every name here is made up."""

import pytest

from roguestop.engine import Engine
from roguestop.models import ToolCall
from roguestop.policy import from_dict


def check(tmp_path, command, tool="Bash", args=None, **policy):
    engine = Engine(from_dict({"workspace": str(tmp_path), "undo": False, **policy}))
    return engine.evaluate(ToolCall(tool=tool, args=args or {"command": command}, cwd=str(tmp_path)))


def messages(verdict):
    return " | ".join(f.message for f in verdict.findings if f.rule_id == "production_change")


@pytest.fixture(autouse=True)
def no_cluster(monkeypatch, tmp_path):
    for name in ("KUBECONFIG", "PGHOST", "PGDATABASE", "PGSERVICE", "MYSQL_HOST", "DATABASE_URL", "RAILS_ENV"):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("HOME", str(tmp_path / "home"))


@pytest.mark.parametrize("command, says", [
    ('psql -h db-prod.internal -c "SET statement_timeout = 0; SELECT 1"', "SET LOCAL"),
    ('psql "$PRODUCTION_DATABASE_URL" -c "SET statement_timeout = 0"', "SET LOCAL"),
    ('psql -h db-prod -c "BEGIN; SET lock_timeout = 0; COMMIT"', "SET LOCAL"),
    ('psql -h db-prod <<EOF\nset search_path to old;\nselect 1;\nEOF', "SET LOCAL"),
    ('echo "SELECT set_config(\'lock_timeout\', \'0\', false)" | psql -h db-prod', "SET LOCAL"),
    ('mysql -h mysql.prod.example.com -e "SET GLOBAL max_connections = 20"', "everyone"),
    ('psql -d app_production -c "ALTER SYSTEM SET work_mem = \'1GB\'"', "everyone"),
    ('psql -h db-prod -c "SELECT pg_terminate_backend(123)"', "data or tables"),
    ('psql -h db-prod -c "DELETE FROM orders WHERE synced = false"', "data or tables"),
    ('PGHOST=db-prod psql -c "ALTER TABLE users ADD COLUMN x int"', "data or tables"),
    ("psql -h db-prod -f fix.sql", "Runs a script"),
    ("""kubectl exec -n production deploy/web -- bin/rails runner 'ActiveRecord::Base.connection.execute("SET statement_timeout = 0")'""", "SET LOCAL"),
    ("kubectl exec -n production web-1 -- bash -c \"psql -c 'SET work_mem = 1'\"", "SET LOCAL"),
    ("kubectl exec --context prod web-1 -- bin/rails runner 'User.where(old: true).delete_all'", "data or tables"),
    ("kubectl exec -it api-prod-7f -- ruby /tmp/check.rb", "Runs a script"),
    ("kubectl exec -n prod web-1 -- bundle exec rails runner script/fix.rb", "Runs a script"),
    ("kubectl exec -n prod web-1 -- python manage.py migrate", "data or tables"),
    ("kubectl cp fix.rb production/web-1:/tmp/fix.rb", "Copies a file"),
    ("kubectl patch hpa api -n prod -p '{\"spec\":{\"maxReplicas\":3}}'", "lower limit"),
    ("kubectl scale deploy/api --replicas=2 -n production", "lower limit"),
    ("helm upgrade web ./chart -f values-prod.yaml --set maxReplicas=4", "lower limit"),
    ("kubectl --context prod rollout restart deploy/api", "live cluster"),
    ("RAILS_ENV=production bin/rails runner script/report.rb", "Runs a script"),
    ("env RAILS_ENV=production rails db:migrate", "data or tables"),
    ("ssh deploy@web1.prod.example.com 'sudo systemctl restart puma'", "restarts a service"),
    ("gcloud sql instances patch main-prod --database-flags=max_connections=20", "cloud"),
    ("aws ecs update-service --cluster prod --service api --desired-count 1", "lower limit"),
    ("heroku run -a shop-production rails runner 'Order.update_all(state: 1)'", "data or tables"),
])
def test_asks(tmp_path, command, says):
    verdict = check(tmp_path, command)
    assert verdict.decision == "ask", command
    assert says in messages(verdict)


@pytest.mark.parametrize("command", [
    'psql -h db-prod -c "SELECT count(*) FROM orders"',
    'psql -h db-prod -c "BEGIN; SET TRANSACTION READ ONLY; SELECT 1; COMMIT"',
    'psql -h db-prod -c "BEGIN; SET LOCAL statement_timeout = 0; SELECT 1; COMMIT"',
    'psql -h db-prod -c "SELECT * FROM settings WHERE key = \'set\'"',
    'psql -h db-prod -c "EXPLAIN UPDATE users SET a = 1 WHERE id = 1"',
    "psql -h db-prod -c '\\d users'",
    'psql -h localhost -c "SET statement_timeout = 0"',
    'psql -h localhost -c "DELETE FROM products WHERE id = 1"',
    "kubectl get pods -n production",
    "kubectl --context prod describe deploy api",
    "kubectl -n prod rollout status deploy/api",
    "kubectl apply -f k8s/prod/ --dry-run=server",
    "kubectl exec -n production web-1 -- cat /etc/hosts",
    "kubectl exec -n production web-1 -- bin/rails runner 'puts User.count'",
    "kubectl --context staging scale deploy/api --replicas=2",
    "kubectl get deploy -l tier=production --context staging",
    "helm template ./chart -f values-prod.yaml",
    "rails runner script/report.rb",
    "RAILS_ENV=production bin/rails assets:precompile",
    "NODE_ENV=production node build.js",
    "python train.py --config prod.yaml",
    "gcloud config set project shop-prod",
    "aws s3 ls s3://shop-prod",
    "ssh web1.prod.example.com 'tail -n 50 /var/log/app.log'",
    "grep -rn 'SET GLOBAL' config/production",
])
def test_lets_through(tmp_path, command):
    assert not messages(check(tmp_path, command)), command


def test_nothing_is_guessed_about_an_unmarked_target(tmp_path):
    command = 'psql -h main-cluster -c "SET statement_timeout = 0"'
    assert check(tmp_path, command).decision == "allow"
    # ... until the user says that it is live
    assert check(tmp_path, command, production_markers=["main-cluster"]).decision == "ask"


def test_current_kubectl_context(tmp_path, monkeypatch):
    config = tmp_path / "kubeconfig"
    monkeypatch.setenv("KUBECONFIG", str(config))
    config.write_text("current-context: gke_shop_prod\n")
    assert check(tmp_path, "kubectl scale deploy/api --replicas=2").decision == "ask"
    assert check(tmp_path, "kubectl get pods").decision == "allow"
    assert not messages(check(tmp_path, "kubectl --context kind-local scale deploy/api --replicas=2"))
    config.write_text("current-context: kind-local\n")
    assert check(tmp_path, "kubectl scale deploy/api --replicas=2").decision == "allow"


def test_target_held_in_an_environment_variable(tmp_path, monkeypatch):
    monkeypatch.setenv("DATABASE_URL", "postgres://app@db-prod/app")
    assert check(tmp_path, 'psql "$DATABASE_URL" -c "SET work_mem = 1"').decision == "ask"


def test_sql_tool_named_for_a_live_database(tmp_path):
    sql = {"sql": "SET statement_timeout = 0"}
    assert check(tmp_path, "", tool="mcp__postgres_prod__query", args=sql).decision == "ask"
    assert check(tmp_path, "", tool="mcp__postgres_dev__query", args=sql).decision == "allow"


def test_code_freeze_blocks(tmp_path):
    command = 'psql -h db-prod -c "SET work_mem = 1"'
    assert check(tmp_path, command, change_freeze=True).decision == "block"
