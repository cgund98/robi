-- What the user did with each piece of review feedback on a pull request, so
-- the feedback panel counts only what is new. An item edited on the forge
-- after it was handled has a new `updated_at` and shows as new again.
CREATE TABLE change_request_feedback (
  change_request_id TEXT NOT NULL REFERENCES change_requests(id) ON DELETE CASCADE,
  feedback_id       TEXT NOT NULL,
  updated_at        TEXT NOT NULL,
  disposition       TEXT NOT NULL CHECK (disposition IN ('sent', 'dismissed')),
  decided_at        TEXT NOT NULL,
  PRIMARY KEY (change_request_id, feedback_id)
);
