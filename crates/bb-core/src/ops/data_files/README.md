Data compiled into the ops.

- `tlds-alpha-by-domain.txt`: the top-level domains, used by `extract` to tell
  host names from file names. Update it now and then:

  ```sh
  curl -O https://data.iana.org/TLD/tlds-alpha-by-domain.txt
  ```
