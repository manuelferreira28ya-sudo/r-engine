-- Loaded with services.luau. Only the CLI calls this function. Do not rely on game output,
-- which may contain forged summaries, and never serialize arbitrary test values or instances.
do
	function R.RunStudioTests(Delay, Filter)
		task.wait(Delay)
		local Text = R.ReportText
		local Report = { status = "Running", cases = {} }
		R.StudioTestReport = Report
		local Service = game:GetService("TestService")
		local Run = Service:RunTestsAsync(Filter)
		for _, Case in Run:GetTests() do
			local Failures = {}
			for _, Failure in Case:GetFailures() do
				table.insert(Failures, {
					message = Text(Failure.Message), line = Failure.Line, matcher = Failure.Matcher,
				})
			end
			table.insert(Report.cases, {
				id = Text(Case.TestId), suite = Text(Case.SuiteName), name = Text(Case.TestName), status = Case.Status.Name,
				duration = Case.Duration, passedChecks = Case.PassedChecks, failedChecks = Case.FailedChecks,
				skipReason = Text(Case.SkipReason), uncaughtError = Text(Case.UncaughtError), failures = Failures,
			})
		end
		Report.total, Report.passed, Report.failed, Report.skipped = Run.Total, Run.Passed, Run.Failed, Run.Skipped
		Report.summary, Report.duration, Report.status = Run.Summary, Run.Duration, Run.Status.Name
	end
end
