# API

The app uses this API itself. It can change in any release.

- Address: `http://localhost:8000/api`. Only this computer can reach it.
- Bodies and answers are JSON. Errors have the form `{"error": "what went wrong"}`
  with a 4xx or 5xx status.
- Without `PRISMNOTE_REQUIRE_LOGIN` no sign-in is needed. With it, send
  `Authorization: Bearer <access_token>`, using the token that
  `POST /api/auth/login` returns for an `email` and `password`.
- Routes under `infra` answer 501: hosting is not supported.

```bash
curl -X POST localhost:8000/api/notebooks -H 'Content-Type: application/json' -d '{"name": "Test"}'
curl -X POST localhost:8000/api/notebooks/<id>/execute -H 'Content-Type: application/json' \
  -d '{"cell_id": "c1", "code": "print(6 * 7)"}'
```

What each route takes is defined by the request types in
[`crates/server/src`](../../crates/server/src).

## Routes

### admin

- `POST /api/admin/groups`
- `POST /api/admin/groups/:group_id/members`
- `DELETE /api/admin/groups/:group_id/members/:user_email`
- `POST /api/admin/audit/logs`
- `GET /api/admin/audit/stats`
- `POST /api/admin/audit/cleanup`

### ai

- `POST /api/ai/explain`
- `POST /api/ai/fix`
- `POST /api/ai/complete`
- `POST /api/ai/edit`
- `POST /api/ai/sql`
- `POST /api/ai/web-search`
- `GET /api/ai/config`
- `POST /api/ai/chat`
- `POST /api/ai/fine-tuning/jobs`
- `GET /api/ai/fine-tuning/jobs/:id`
- `POST /api/ai/fine-tuning/jobs/:id/start`
- `POST /api/ai/fine-tuning/jobs/:id/cancel`
- `GET /api/ai/fine-tuning/jobs/:id/checkpoints`
- `POST /api/ai/inference/endpoints`
- `DELETE /api/ai/inference/endpoints/:id`
- `GET /api/ai/compute/runpod-instances`

### airflow

- `GET /api/airflow/dags`
- `POST /api/airflow/dags/:dag_id/trigger`
- `GET /api/airflow/dags/:dag_id/status`
- `POST /api/airflow/generate-dag`

### auth

- `GET /api/auth/status`
- `POST /api/auth/register`
- `POST /api/auth/login`
- `POST /api/auth/google`
- `POST /api/auth/refresh`
- `GET /api/auth/me`
- `POST /api/auth/logout`
- `GET /api/auth/sessions`
- `DELETE /api/auth/sessions/:session_id`

### cache

- `GET /api/cache/stats`
- `POST /api/cache/clear`

### catalog

- `POST /api/catalog/register`
- `GET /api/catalog/list`
- `GET /api/catalog/search`
- `POST /api/catalog/scan`
- `DELETE /api/catalog/:catalog_id`

### cloud-storage

- `POST /api/cloud-storage`
- `DELETE /api/cloud-storage/:name`

### cloud-warehouses

- `POST /api/cloud-warehouses/:id/query-code`
- `POST /api/cloud-warehouses`
- `POST /api/cloud-warehouses/:id/test`
- `POST /api/cloud-warehouses/:id/query`
- `GET /api/cloud-warehouses/:id/databases`
- `GET /api/cloud-warehouses/:id/databases/:db/tables`
- `POST /api/cloud-warehouses/:id/estimate-cost`

### data

- `POST /api/data/preview`
- `GET /api/data/column-stats`

### databases

- `GET /api/databases`
- `POST /api/databases/:id/test`
- `POST /api/databases/:id/query`
- `POST /api/databases/:id/query-code`
- `DELETE /api/databases/:id`

### dbt

- `GET /api/dbt/config`

### deploy

- `GET /api/deploy/artifacts`

### docker

- `GET /api/docker/containers`
- `POST /api/docker/containers/execute`
- `POST /api/docker/containers/:container_id/start`
- `POST /api/docker/containers/:container_id/stop`
- `DELETE /api/docker/containers/:container_id`
- `POST /api/docker/containers/create`
- `GET /api/docker/containers/:container_id/logs`
- `GET /api/docker/containers/:container_id/stats`
- `GET /api/docker/containers/:container_id/files/:path`
- `GET /api/docker/containers/:container_id/files-list/:path`
- `POST /api/docker/images/pull`
- `POST /api/docker/sandbox/execute`
- `GET /api/docker/sandbox/available`

### explore

- `POST /api/explore/overview`
- `POST /api/explore/schema`
- `POST /api/explore/describe`
- `POST /api/explore/lineage`
- `POST /api/explore/page`
- `POST /api/explore/profile`
- `POST /api/explore/aggregate`
- `POST /api/explore/export-code`

### format

- `POST /api/format`

### fs

- `GET /api/fs/list`
- `GET /api/fs/read`
- `POST /api/fs/mkdir`
- `POST /api/fs/new-file`
- `POST /api/fs/write`
- `POST /api/fs/rename`
- `POST /api/fs/delete`
- `POST /api/fs/move`
- `POST /api/fs/copy`
- `POST /api/fs/upload`

### git

- `GET /api/git/status`
- `POST /api/git/init`
- `POST /api/git/clone`
- `POST /api/git/commit`
- `POST /api/git/push`
- `POST /api/git/pull`

### github

- `POST /api/github/configure`

### governance

- `POST /api/governance/set`
- `GET /api/governance/pii-columns`

### infra

- `GET /api/infra/k8s/manifest`
- `POST /api/infra/k8s/deploy`
- `GET /api/infra/k8s/pods`
- `GET /api/infra/docker/compose`

### jobs

- `GET /api/jobs`
- `GET /api/jobs/:id`
- `POST /api/jobs/:id/run`
- `POST /api/jobs/run-by-name/:name`
- `GET /api/jobs/:id/airflow-dag`

### kernel

- `GET /api/kernel/python`

### lineage

- `POST /api/lineage/add`
- `GET /api/lineage/:table/:column`

### notebooks

- `GET /api/notebooks`
- `GET /api/notebooks/:id`
- `POST /api/notebooks/:id/execute`
- `POST /api/notebooks/:id/kernel/interrupt`
- `POST /api/notebooks/:id/kernel/restart`
- `GET /api/notebooks/:id/kernel/variables`
- `POST /api/notebooks/:id/suggest-libraries`
- `POST /api/notebooks/:id/libraries/ignore`
- `GET /api/notebooks/:id/libraries/ignored`
- `POST /api/notebooks/:id/execution-plan`
- `POST /api/notebooks/:id/collaborate`
- `GET /api/notebooks/:id/collaborators`
- `GET /api/notebooks/:id/comments`
- `DELETE /api/notebooks/:id/comments/:comment_id`
- `POST /api/notebooks/:id/lineage`
- `POST /api/notebooks/:id/files`
- `GET /api/notebooks/:id/files/:file_id`
- `POST /api/notebooks/:id/github/sync`
- `POST /api/notebooks/:id/github/push`
- `POST /api/notebooks/:id/github/pull`
- `GET /api/notebooks/:id/github/status`
- `GET /api/notebooks/:id/dbt/models`
- `POST /api/notebooks/:id/dbt/run`
- `POST /api/notebooks/:id/dbt/test`
- `GET /api/notebooks/accessible`
- `POST /api/notebooks/:id/share`
- `DELETE /api/notebooks/:id/access/:user_email`
- `GET /api/notebooks/:notebook_id/cells/:cell_id/executions`
- `GET /api/notebooks/:notebook_id/execution-stats`

### pii

- `POST /api/pii/detect`
- `POST /api/pii/detect-batch`

### quality

- `POST /api/quality/assertion`
- `DELETE /api/quality/assertion/:id`
- `GET /api/quality/score`
- `GET /api/quality/run-checks`

### queries

- `POST /api/queries`
- `GET /api/queries/favorites`
- `GET /api/queries/search`
- `DELETE /api/queries/:query_id`
- `POST /api/queries/:query_id/favorite`

### rill

- `POST /api/rill/projects`
- `GET /api/rill/projects/:project_id`
- `GET /api/rill/projects/:project_id/export`
- `POST /api/rill/dashboards`
- `GET /api/rill/dashboards/:project_id/:dashboard_id/embed`
- `POST /api/rill/tiles`

### search

- `POST /api/search`

### settings

- `GET /api/settings/display`
- `GET /api/settings/fonts/mac`

### spark

- `POST /api/spark/sessions`
- `GET /api/spark/sessions/:id`

### sql

- `POST /api/sql/execute`
- `POST /api/sql/optimize`
- `POST /api/sql/complete`

### terminal

- `POST /api/terminal/exec`
