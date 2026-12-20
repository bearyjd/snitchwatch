# O04-2 Bridge log ring

Base this slice on the O04-1 correlation envelope. Keep bridge options and wire
messages unchanged.

1. Add a failing CLI subscriber test for marker admission, field shape, message
   limits and eviction. Use an isolated ring and a scoped subscriber.
2. Implement the process-wide ring in the bridge crate and install its capture
   layer beside the existing CLI stderr layer. Keep the stderr filters in place.
3. Mark command sends, correlated replies and the reviewed late or unknown
   daemon-reply warnings. Use typed correlation values and sealed enum names.
4. Parse marked callsites with Syn and test the guard against malformed and
   concealed markers. Run the ring, source guard and correlation tests.
