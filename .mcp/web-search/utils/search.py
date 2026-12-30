#!/usr/bin/env python3
"""
search.py
Author: Kirk LaSalle
"""

import ipaddress
import logging
import socket
from typing import List, Dict, Any, Optional
from urllib.parse import urlparse
import aiohttp
from duckduckgo_search import DDGS

logger = logging.getLogger("web-search-mcp.search")


def _validate_public_url(url: str) -> None:
    parsed = urlparse((url or "").strip())
    if parsed.scheme not in {"http", "https"} or not parsed.hostname:
        raise ValueError(f"Disallowed URL: {url!r}")
    host = parsed.hostname
    if host.lower() in {"localhost", "localhost.localdomain"} or host.lower().endswith(".local"):
        raise ValueError(f"Disallowed local hostname: {host!r}")
    for info in socket.getaddrinfo(host, parsed.port or (443 if parsed.scheme == "https" else 80), type=socket.SOCK_STREAM):
        ip = ipaddress.ip_address(info[4][0])
        if not ip.is_global:
            raise ValueError(f"SSRF blocked non-public IP {ip} for {host!r}")

async def perform_search(
    query: str, 
    num_results: int = 5, 
    safe_search: bool = True,
    timeout: int = 30
) -> List[Dict[str, Any]]:
    """
    Perform a web search using DuckDuckGo.
    
    Args:
        query: Search query
        num_results: Number of results to return
        safe_search: Whether to enable safe search
        timeout: Timeout in seconds
    
    Returns:
        List of dictionaries containing search results
    """
    logger.info(f"Performing search for: {query}")
    results = []
    
    try:
        # Use DuckDuckGo Search
        with DDGS() as ddgs:
            ddg_results = list(ddgs.text(
                query, 
                region='wt-wt',  # Worldwide results
                safesearch=safe_search,
                timelimit=None,  # No time limit
                max_results=num_results
            ))
            
            # Process the results
            for idx, result in enumerate(ddg_results):
                if idx >= num_results:
                    break
                    
                results.append({
                    "title": result.get("title", "No Title"),
                    "content": result.get("body", "No content available"),
                    "url": result.get("href", ""),
                    "citation": None  # Will be filled by citation module
                })
    
    except Exception as e:
        logger.error(f"Search error: {e}")
        # Fallback to basic results
        results.append({
            "title": "Search Error",
            "content": f"Failed to retrieve search results: {str(e)}",
            "url": "",
            "citation": None
        })
    
    logger.info(f"Found {len(results)} results for query: {query}")
    return results

async def fetch_page_content(url: str) -> Optional[str]:
    """
    Fetch the content of a web page for better citation information.
    
    Args:
        url: The URL to fetch
    
    Returns:
        HTML content of the page or None if failed
    """
    try:
        _validate_public_url(url)
        async with aiohttp.ClientSession() as session:
            async with session.get(url, timeout=10, allow_redirects=False) as response:
                if response.status == 200:
                    raw = await response.content.read(2 * 1024 * 1024)
                    return raw.decode("utf-8", errors="replace")
                else:
                    logger.warning(f"Failed to fetch {url}: Status {response.status}")
                    return None
    except Exception as e:
        logger.warning(f"Error fetching {url}: {e}")
        return None
