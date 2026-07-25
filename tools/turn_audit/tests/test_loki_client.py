from loki_client import LokiClient, METRICS_JOB_LABEL


class _FakeResp:
    def __init__(self, json_body):
        self._json = json_body

    def raise_for_status(self):
        pass

    def json(self):
        return self._json


class _FakeSession:
    def __init__(self):
        self.get_calls = []
        self.post_calls = []

    def get(self, url, params=None, timeout=None):
        self.get_calls.append((url, params))
        return _FakeResp(
            {
                "data": {
                    "result": [
                        {
                            "stream": {"unit": "radiobox-orchestrator.service"},
                            "values": [["200", "line-b"], ["100", "line-a"]],
                        }
                    ]
                }
            }
        )

    def post(self, url, json=None, timeout=None):
        self.post_calls.append((url, json))
        return _FakeResp({})


def test_query_range_flattens_and_sorts_by_ts():
    session = _FakeSession()
    client = LokiClient("http://loki.example:3100", session=session)
    lines = client.query_range("some query", start_ns=0, end_ns=1000)
    assert [l.line for l in lines] == ["line-a", "line-b"]
    assert lines[0].ts_ns == 100
    assert lines[0].labels["unit"] == "radiobox-orchestrator.service"
    assert session.get_calls[0][1]["query"] == "some query"


def test_push_line_builds_streams_body():
    session = _FakeSession()
    client = LokiClient("http://loki.example:3100", session=session)
    client.push_line('{"a": 1}', labels={"job": METRICS_JOB_LABEL, "date": "2026-07-24"}, ts_ns=123)
    url, body = session.post_calls[0]
    assert url.endswith("/loki/api/v1/push")
    stream = body["streams"][0]
    assert stream["stream"] == {"job": METRICS_JOB_LABEL, "date": "2026-07-24"}
    assert stream["values"] == [["123", '{"a": 1}']]
