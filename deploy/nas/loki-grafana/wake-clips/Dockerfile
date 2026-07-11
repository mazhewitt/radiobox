# Wake-clips receiver — stdlib-only Python HTTP PUT sink (see receiver.py).
# Built (not pulled) like span-export so the runtime needs no network at start.
FROM python:3.12-alpine

COPY receiver.py /receiver.py

# Unbuffered so container logs stream live.
ENV PYTHONUNBUFFERED=1
CMD ["python3", "/receiver.py"]
